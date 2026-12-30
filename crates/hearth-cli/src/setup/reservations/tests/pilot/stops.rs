use super::evidence::returned;
mod send;
use super::*;
use hearth_client::{
    device::{Response, Scope},
    document::Signed,
    managed::{Attestation, Cessation, Ending as Outcome, Handback, OwnerRun, Proof, Stage},
};

struct Trial {
    url: String,
    lab: Pilot,
    finish: tokio::sync::oneshot::Sender<()>,
    server: tokio::task::JoinHandle<()>,
    book: Book,
    request: Request,
    reply: Disposition,
    handback: Signed<Handback>,
    events: Vec<(StopTarget, Proof)>,
}

impl Trial {
    fn run(&self) -> OwnerRun<'_> {
        OwnerRun {
            plan: &self.lab.plan,
            policy: &self.lab.nodes[0].consent,
            request: &self.request,
            reply: &self.reply,
        }
    }

    async fn close(self) {
        self.finish.send(()).unwrap();
        self.server.await.unwrap();
    }

    async fn new(stops: u8) -> Self {
        Self::after(Pilot::open(2).await, stops, 1).await
    }

    async fn after(mut lab: Pilot, stops: u8, sequence: u8) -> Self {
        let home = lab.home.clone();
        let node = &mut lab.nodes[0];
        let (mut book, _, request, reply) = node.poll(&home, &lab.plan, sequence);
        let pin = &node.consent.host;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let control = OwnerClient::new(
            &url,
            &pin.owner.guild.key,
            Credentials::new("github:alice", "home.example", key(2)),
        )
        .unwrap();
        let (finish, done) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            serve(home, listener, async {
                let _ = done.await;
            })
            .await
            .unwrap();
        });
        let mut frozen = Vec::new();
        for n in 0..stops {
            let request_id = id(71 + n);
            let Response::Stop {
                targets, revision, ..
            } = control
                .send(Command::Stop {
                    request_id: request_id.clone(),
                    scope: Scope::All,
                })
                .await
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(targets.len(), 2);
            assert_eq!(revision, u32::from(n) + 1);
            frozen.push(StopTarget::read(&lab.home, pin, &request_id).unwrap());
        }
        let handback = returned(
            &mut book,
            node,
            &reply,
            Outcome::NoStart,
            String::new(),
            now(),
        );
        assert!(handback.body.unit.is_empty());
        let events = frozen
            .into_iter()
            .map(|target| {
                let report = Cessation {
                    barrier: target.barrier().digest().unwrap(),
                    local_barrier: node.consent.local_barrier,
                    stage: Stage::Returned,
                    exit: handback.body.exit.clone(),
                    handback: handback.body.reference(),
                    observed: now(),
                }
                .sign(&key(node.n + 10))
                .unwrap();
                let seal = Attestation {
                    cessation: report.body.reference(),
                    issued: now(),
                }
                .sign(&key(node.n + 20))
                .unwrap();
                (target, Proof { report, seal })
            })
            .collect();
        Self {
            url,
            lab,
            finish,
            server,
            book,
            request,
            reply,
            handback,
            events,
        }
    }

    fn save(&self, index: usize, proof: &Proof) -> Result<bool> {
        self.book.queue_stop_return(
            &self.lab.nodes[0].local,
            &self.run(),
            &self.events[index].0,
            &self.handback,
            proof,
        )
    }
}

#[tokio::test]
async fn saving_a_fenced_no_start_never_invents_a_second_grant_or_receipt() {
    let t = Trial::new(2).await;
    let first = &t.events[0].1;
    let next = &t.events[1].1;
    let other = &t.lab.nodes[1];
    let pending = || {
        t.book
            .db
            .query_row("SELECT COUNT(*) FROM stop_outbox WHERE sent=0", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert!(t.save(0, next).is_err());
    let mut bad = first.clone();
    bad.seal.body.issued += 1;
    assert!(t.save(0, &bad).is_err());
    assert!(
        t.book
            .queue_stop_return(&other.local, &t.run(), &t.events[0].0, &t.handback, first)
            .is_err()
    );
    assert_eq!(pending(), 0);
    t.book
        .db
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON stop_outbox
        BEGIN SELECT RAISE(ABORT,'no space'); END;",
        )
        .unwrap();
    assert!(t.save(0, first).is_err());
    assert_eq!(pending(), 0);
    t.book.db.execute_batch("DROP TRIGGER refuse").unwrap();
    assert!(t.save(0, first).unwrap());
    assert!(!t.save(0, first).unwrap());
    let mut alternate = first.report.body.clone();
    alternate.local_barrier += 1;
    let report = alternate.sign(&key(11)).unwrap();
    let seal = Attestation {
        cessation: report.body.reference(),
        issued: now(),
    }
    .sign(&key(21))
    .unwrap();
    assert!(t.save(0, &Proof { report, seal }).is_err());
    assert_eq!(pending(), 1);
    assert!(t.save(1, next).unwrap());
    assert_eq!(pending(), 2);
    for (target, _) in &t.events {
        let b = target.barrier();
        let (_, counts) = t
            .lab
            .home
            .managed_stop_counts(&b.host.owner, &b.request)
            .unwrap();
        assert_eq!(
            (
                counts.intake_closed,
                counts.execution_confirmed,
                counts.handback_confirmed
            ),
            (0, 0, 0)
        );
    }
    t.close().await;
}
