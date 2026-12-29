use super::*;
use super::{
    artifact::{finish, request},
    batch::batch,
    fixture::ProofCase,
    journal::entries,
    panel::voter,
    release::proof,
    screen::{Rig, install},
    witness::reopen,
};
use hearth_client::{
    auth::{request_payload, sha256_hex},
    device::{Command, OwnerRequest, Response, Scope},
    scoped::{Inspect, Lookup},
};

fn stop_one(provider: &Broker, c: &ProofCase) {
    let h = &c.rig.p.machine.body.host;
    let who = &h.owner;
    assert_eq!(who.key, key(41).public_key());
    let command = Command::Stop {
        request_id: id(211),
        scope: Scope::One {
            target: h.device.target.clone(),
        },
    };
    let body = OwnerRequest {
        version: 1,
        broker_key: who.guild.key.clone(),
        command,
    };
    let now = Utc::now();
    let payload = request_payload(
        &who.guild.domain,
        &who.member,
        "POST",
        "/v1/devices/owner?nonce=0123456789abcdef",
        now.timestamp_millis(),
        &serde_json::to_vec(&body).unwrap(),
    );
    let signature = key(41).sign(&payload);
    hearth_core::verify_signature(&who.key, &payload, &signature).unwrap();
    let req = crate::SignedRequest {
        sha256: sha256_hex(payload.as_bytes()),
        signed_at: now,
    };
    for broker in [provider, &reopen(provider)] {
        let reply = broker.owner_control(&who.member, &req, &body, now).unwrap();
        let Response::Stop {
            revision, targets, ..
        } = reply.data
        else {
            panic!("stop reply expected")
        };
        assert_eq!((revision, targets.len()), (1, 1));
    }
}

#[test]
fn an_automatic_rehearsal_moves_only_the_unanswered_choice_after_stop_and_both_returns() {
    let a = Lab::new();
    let b = Lab::for_domain("away.example");
    let (h, p) = (&a.broker, &b.broker);
    let link = locks::link(h, p);
    let mut group = batch(&a, &b, &link, true);
    let lost = group.remove(0);
    let r = &lost.rig;
    let s = &lost.trial.selection;
    let job = &r.job;
    let local = || r.local();
    assert!(p.current_scoped(h, &r.offer(&local), s));
    stop_one(p, &lost);
    let (home, provider) = (reopen(h), reopen(p));
    assert!(!provider.current_scoped(&home, &r.offer(&local), s));
    assert!(lost.observe(&home, &provider).is_err());
    let inspect = Inspect {
        requester: a.owner.clone(),
        target: Lookup::Show { job: job.clone() },
        request: id(210),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(2))
    .unwrap();
    let file = home.scoped_read(&a.owner, &inspect).unwrap().file.unwrap();
    let outsider = participant(&b, 43);
    let host = install(&b, &outsider, 43, 7);
    let wrong = Rig::new(&a, &b, Some(&link), &file, &host, 43, 7);
    assert!(
        provider
            .reserve_scoped(&home, &wrong.offer(&|| wrong.local()))
            .is_err()
    );
    let alternate = voter(&b, 42);
    let host = install(&b, &alternate, 42, 6);
    let next = Rig::new(&a, &b, Some(&link), &file, &host, 42, 6);
    let bid = {
        let live = || next.local();
        let offer = next.offer(&live);
        let limits = super::assess::for_route(&a, &b, &next.route, 8, 25.0);
        let bid = provider.reserve_scoped(&home, &offer).unwrap();
        assert!(
            provider
                .choose_scoped(&home, &offer, &bid)
                .unwrap()
                .is_none()
        );
        let evidence = proof(r, &s.bid, 1);
        let release = provider
            .release_scoped(&home, job, &r.route, &s.bid, &evidence)
            .unwrap();
        assert!(p.choose_scoped(h, &offer, &bid).unwrap().is_none());
        let again = reopen(p)
            .release_scoped(h, job, &r.route, &s.bid, &evidence)
            .unwrap();
        assert_eq!(release, again);
        assert!(home.acknowledge_scoped_return(job, &release).unwrap());
        assert!(!h.acknowledge_scoped_return(job, &again).unwrap());
        assert!(provider.pull_scoped_trial(&home, &offer, &limits).is_err());
        assert_eq!(provider.recover_scoped_bid(&host, &next.p).unwrap(), bid);
        let unused = provider
            .release_scoped(&home, job, &next.route, &bid, &proof(&next, &bid, 6))
            .unwrap();
        assert!(unused.body.choice.is_empty());
        assert!(provider.pull_scoped_trial(&home, &offer, &limits).is_err());
        bid
    };
    let next = super::race::renew(&next, 42, 6);
    let replacement = ProofCase::new(&a, &b, &file, next, 42, 6);
    let chosen = &replacement.trial.selection;
    assert_ne!(chosen.bid, bid);
    assert_eq!(
        chosen.bid,
        provider
            .recover_scoped_bid(&host, &replacement.rig.p)
            .unwrap()
    );
    assert_eq!(chosen.route.willing.body.writer, alternate);
    assert_eq!(
        (chosen.choice.body.shard, chosen.choice.body.attempt),
        (0, 2)
    );
    assert!(lost.observe(h, p).is_err());
    group.insert(0, replacement);
    for i in [1, 0, 3, 2] {
        finish(&a, &b, &group[i]);
    }
    for (index, c) in group.iter().enumerate() {
        let s = &c.trial.selection;
        let n = if index == 0 { 6 } else { index as u8 + 1 };
        let returned = p
            .release_scoped(h, job, &c.rig.route, &s.bid, &proof(&c.rig, &s.bid, n))
            .unwrap();
        h.acknowledge_scoped_return(job, &returned).unwrap();
    }
    assert_eq!((entries(h), entries(p)), (4, 4));
    let (receipt, bytes) = reopen(h)
        .fetch_scoped_trial(&a.owner, job, &request(&a, &group[0], 212))
        .unwrap();
    let expected: Vec<_> = group
        .iter()
        .flat_map(|c| c.out.bytes.iter().copied())
        .collect();
    assert_eq!(bytes, expected);
    assert_eq!(receipt.body.digest, sha256_hex(&bytes));
    h.transact(|db|{
        let (all,closed,samples):(u32,u32,u32)=db.query_row(
            "SELECT COUNT(*),COUNT(returned_ms),(SELECT COUNT(*) FROM scoped_samples) FROM scoped_choices",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        assert_eq!((all,closed,samples),(5,5,4));
        Ok(())
    }).unwrap();
}
