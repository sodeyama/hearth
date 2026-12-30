use super::*;
use hearth_client::{
    capacity::{Agreement, Browse, Selection},
    invitation::{Endpoint, Operation, Transcript},
};

fn pair(a: &Broker, b: &Broker) -> (Transcript, Agreement) {
    let left = a.admission_home().unwrap();
    let right = b.admission_home().unwrap();
    let offer = a
        .propose_introduction(
            format!("https://{}/", left.domain),
            Endpoint {
                guild: right.clone(),
                origin: format!("https://{}/", right.domain),
            },
        )
        .unwrap();
    let h = offer.invitation.body.reference();
    let id = &offer.invitation.body.id;
    let first = a
        .record_introduction(&offer, &right.key, &h, Operation::Approve)
        .unwrap();
    let second = b
        .record_introduction(&first, &left.key, &h, Operation::Approve)
        .unwrap();
    let active = a
        .record_introduction(&second, &right.key, &h, Operation::Exchange)
        .unwrap();
    let initiator = a.approve_capacity(id, &right, &h).unwrap();
    assert!(b.approve_capacity(id, &left, &h).is_err());
    b.record_introduction(&active, &left.key, &h, Operation::Exchange)
        .unwrap();
    let recipient = b.approve_capacity(id, &left, &h).unwrap();
    (
        active,
        Agreement {
            initiator,
            recipient,
        },
    )
}

#[test]
fn only_the_agreed_viewer_reads_a_live_advertisement_and_either_end_stops_it() {
    for reverse in [false, true] {
        let local = Lab::for_domain("a.example");
        let remote = Lab::for_domain("z.example");
        let (lab, dst) = if reverse {
            (&remote, &local)
        } else {
            (&local, &remote)
        };
        let (a, b) = (&lab.broker, &dst.broker);
        let (host, r) = lab.install(1);
        a.enroll_execution_at(&host, &r, || BASE + 10).unwrap();
        a.transact(|db| {
            db.execute(
                "UPDATE owner_devices SET last_seen_s=?1",
                [Utc::now().timestamp()],
            )?;
            Ok(())
        })
        .unwrap();
        let viewer = Account {
            guild: dst.owner.guild.clone(),
            member: format!("github:bob@{}", dst.owner.guild.domain),
            key: key(200).public_key(),
        };
        b.add_member(
            Identity::new(
                "github:bob",
                viewer.guild.domain.as_str(),
                viewer.key.clone(),
            ),
            Utc::now(),
        )
        .unwrap();
        let (doc, pact) = pair(&local.broker, &remote.broker);
        let id = &doc.invitation.body.id;
        let aud = Audience {
            viewer: viewer.clone(),
            agreement: Some(pact.reference()),
        };
        let issue = |contract: &Agreement| {
            a.partner_challenge(b, id, contract, &lab.owner, &host.device.target, &aud)
        };
        assert!(
            a.capacity_challenge(&lab.owner, &host.device.target, &aud)
                .is_err()
        );
        let mut forged = pact.clone();
        forged.recipient.signature.clear();
        assert!(issue(&forged).is_err());
        let c = issue(&pact).unwrap();
        let mut n = Notice {
            host: host.clone(),
            audience: aud.clone(),
            generation: c.generation.clone(),
            revision: c.revision,
            sequence: 1,
            observed_ms: c.issued_ms,
            expires_ms: c.issued_ms + 45000,
            disclosure: Some(Disclosure {
                label: "Study".into(),
                runtime: crate::MlxRuntime::reference(),
                memory_gib: Some(4),
                free: true,
            }),
        };
        let publish = n.clone().sign(&key(2)).unwrap();
        assert!(a.update_capacity(&publish).is_err());
        assert!(a.partner_notice(b, id, &pact, &publish).unwrap());
        let new = |i: u8| Browse {
            issuer: lab.owner.guild.clone(),
            audience: aud.clone(),
            request: super::super::id(i),
            observed_ms: Utc::now().timestamp_millis(),
            selection: Selection::Page { after: None },
        };
        let ask = |q: Browse| a.partner_capacity(b, id, &pact, &q.sign(&key(200)).unwrap());
        assert!(a.read_capacity(&viewer, &new(1)).is_err());
        assert!(
            a.partner_capacity(b, id, &pact, &new(1).sign(&key(2)).unwrap())
                .is_err()
        );
        let sent = new(1);
        let answer = ask(sent.clone()).unwrap();
        assert_eq!(answer.page.rows.len(), 1);
        assert_eq!(answer.page.rows[0].slot, c.generation);
        assert!(ask(sent).is_err());
        let mut detail = new(2);
        detail.selection = Selection::Exact {
            slot: c.generation.clone(),
        };
        let found = ask(detail.clone()).unwrap();
        assert_eq!(found.page.rows.len(), 1);
        assert_eq!(found.page.rows[0].slot, answer.page.rows[0].slot);
        detail.request = super::super::id(3);
        detail.audience.viewer = dst.owner.clone();
        assert!(
            a.partner_capacity(b, id, &pact, &detail.sign(&key(2)).unwrap())
                .unwrap()
                .page
                .rows
                .is_empty()
        );

        let ending = local
            .broker
            .record_introduction(
                &doc,
                &remote.owner.guild.key,
                &doc.invitation.body.reference(),
                Operation::End,
            )
            .unwrap();
        assert!(ask(new(4)).is_err());
        assert!(issue(&pact).is_err());
        assert!(a.partner_notice(b, id, &pact, &publish).is_err());
        n.disclosure = None;
        n.sequence += 1;
        n.revision += 1;
        assert!(a.update_capacity(&n.sign(&key(2)).unwrap()).unwrap());
        remote
            .broker
            .record_introduction(
                &ending,
                &local.owner.guild.key,
                &doc.invitation.body.reference(),
                Operation::Exchange,
            )
            .unwrap();
        assert!(ask(new(5)).is_err());
        assert!(a.peer(&dst.owner.guild.domain).is_none());
    }
}
