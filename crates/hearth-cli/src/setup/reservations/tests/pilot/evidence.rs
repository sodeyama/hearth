use super::*;
use hearth_client::{
    document::Signed,
    managed::{Ending as Outcome, Handback},
};

struct Returner<'a> {
    node: &'a Node,
    exit: Exit,
    reply: Option<Receipt>,
}

#[cfg(target_os = "macos")]
pub(super) fn custodian(node: &Node, exit: Exit) -> impl Custodian + '_ {
    Returner {
        node,
        exit,
        reply: None,
    }
}

impl Enforcer for Returner<'_> {
    fn host_directory(&self) -> &Path {
        self.node.local.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.node.local.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        self.node.local.live(ticket)
    }
}
impl Custodian for Returner<'_> {
    fn verified_exit(&self, target: &Target) -> Option<Exit> {
        (self.exit.target == *target).then_some(self.exit)
    }
    fn previous_receipt(&self, _: Id) -> Option<Receipt> {
        self.reply
    }
    fn quarantine(&self, _: Id) -> Option<Reservation> {
        self.node.local.observed
    }
    fn return_exact(&mut self, exit: &Exit) -> Option<Receipt> {
        assert_eq!(*exit, self.exit);
        self.reply = Some(Receipt {
            exit: *exit,
            confirmation: [68; 32],
        });
        self.reply
    }
}

pub(super) fn returned(
    book: &mut Book,
    node: &Node,
    d: &Disposition,
    ending: Outcome,
    result: String,
    at: i64,
) -> Signed<Handback> {
    let grant = &d.award.as_ref().unwrap().grant.body;
    let reservation = book.outstanding().unwrap().unwrap();
    let target = book.target(&reservation).unwrap();
    let proof = Handback {
        grant: grant.reference(),
        reservation: reservation.commitment(),
        unit: target.unit.map(hex::encode).unwrap_or_default(),
        ending,
        result,
        exit: hex::encode([67; 32]),
        confirmation: hex::encode([68; 32]),
        observed: at,
    }
    .sign(&key(node.n + 20))
    .unwrap();
    let exit = Exit {
        target,
        ending: if ending == Outcome::NoStart {
            Ending::NeverStarted
        } else {
            Ending::Reaped
        },
        proof: [67; 32],
    };
    let mut host = Returner {
        node,
        exit,
        reply: None,
    };
    book.record_exit(&reservation, &host).unwrap();
    book.hand_back(&reservation, &mut host).unwrap();
    proof
}

#[tokio::test]
async fn a_local_receipt_and_the_signed_handback_must_match_exactly() {
    let mut lab = Pilot::open(1).await;
    let node = &mut lab.nodes[0];
    let (mut book, _held, r, d) = node.poll(&lab.home, &lab.plan, 1);
    let at = d.answer.body.decided + 10;
    let seal = returned(&mut book, node, &d, Outcome::NoStart, String::new(), at);
    let book = Book::open(&node.local).unwrap();
    assert!(book.verified_return(&r, &d, &seal, at).is_ok());
    for change in [
        Handback {
            exit: hex::encode([69; 32]),
            ..seal.body.clone()
        },
        Handback {
            confirmation: hex::encode([69; 32]),
            ..seal.body.clone()
        },
        Handback {
            unit: hex::encode([70; 32]),
            ..seal.body.clone()
        },
        Handback {
            ending: Outcome::Interrupted,
            unit: hex::encode([70; 32]),
            ..seal.body.clone()
        },
    ] {
        let other = change.sign(&key(21)).unwrap();
        assert!(other.returned(&node.consent.host, &r, &d, at));
        assert!(book.verified_return(&r, &d, &other, at).is_err());
    }
}
