mod load;
use super::*;
#[test]
fn progress_is_an_owner_only_aggregate_and_does_not_recover_missing_proofs() {
    use hearth_client::managed::view::{Inspect, Readout};
    let l = Lab::new();
    let (_, policies) = pool(&l, 2, 8);
    let b = &l.broker;
    let query = Inspect::Stop { request_id: id(76) };
    assert!(b.managed_view(&l.owner, &query).is_err());
    stop(&l, 76, BASE + 211);
    acknowledge(&l, 1);
    acknowledge(&l, 2);
    let global = stored(&l, 76).unwrap().1;
    let pin = &global[0].0;
    let idle = proof(pin, 1, Stage::Idle, BASE + 212, &hash(11), "");
    b.record_stop_at(&pin.host, &id(76), &idle, || BASE + 214)
        .unwrap();
    let value = b.managed_view(&l.owner, &query).unwrap();
    assert!(value.answers(&l.owner, &query));
    let public = serde_json::to_string(&value.data).unwrap();
    for p in policies {
        let h = &p.host;
        for hidden in [
            &h.device.target.id,
            &h.device.execution,
            &h.enforcer,
            &h.pool,
            &h.instance,
        ] {
            assert!(!public.contains(hidden));
        }
    }
    let Readout::Stop {
        revision, counts, ..
    } = value.data
    else {
        panic!()
    };
    assert_eq!(revision, 1);
    assert_eq!(
        (
            counts.intake_closed,
            counts.execution_confirmed,
            counts.idle,
            counts.handback_confirmed
        ),
        (2, 1, 1, 0)
    );
    let identity = Identity::new(
        "github:neighbor",
        &l.owner.guild.domain,
        key(41).public_key(),
    );
    let other = Account {
        member: identity.canonical_id(),
        key: identity.public_key.clone(),
        guild: l.owner.guild.clone(),
    };
    b.add_member(identity, instant(BASE - 1000)).unwrap();
    assert!(b.managed_view(&other, &query).is_err());
    l.install(3);
    stop(&l, 77, BASE + 215);
    let missing = Inspect::Stop { request_id: id(77) };
    let Readout::Stop { counts, .. } = b.managed_view(&l.owner, &missing).unwrap().data else {
        panic!()
    };
    assert_eq!(counts, Counts::control_only(0, 3).unwrap());
    assert!(stored(&l, 77).is_none());
}
use super::{
    dispatch::{pool, request},
    retire::interrupted,
    stop::{stop, stored},
};
use hearth_client::managed::{Attestation, Barrier, Cessation, Counts, Ending, Proof, Stage};

pub(super) fn proof(
    b: &Barrier,
    n: u8,
    stage: Stage,
    at: i64,
    exit: &str,
    handback: &str,
) -> Proof {
    let report = Cessation {
        barrier: b.digest().unwrap(),
        local_barrier: 1,
        stage,
        exit: exit.into(),
        handback: handback.into(),
        observed: at,
    }
    .sign(&key(n + 3))
    .unwrap();
    let seal = Attestation {
        cessation: report.body.reference(),
        issued: at + 1,
    }
    .sign(&key(n + 50))
    .unwrap();
    Proof { report, seal }
}

#[test]
fn a_historical_stop_recipient_must_match_the_exact_frozen_authority() {
    let l = Lab::new();
    let (_, devices) = pool(&l, 2, 8);
    stop(&l, 76, BASE + 211);
    let b = &l.broker;
    let (barrier, floor, at) = b.managed_stop_barrier(&devices[0].host, &id(76)).unwrap();
    assert!(b.matches_managed_stop(&barrier, floor, at).unwrap());
    assert!(!b.matches_managed_stop(&barrier, floor + 1, at).unwrap());
    assert!(!b.matches_managed_stop(&barrier, floor, at + 1).unwrap());
    let mut other = barrier.clone();
    other.revision += 1;
    assert!(!b.matches_managed_stop(&other, floor, at).unwrap());
    other = barrier.clone();
    other.host.device.target.generation += 1;
    assert!(b.matches_managed_stop(&other, floor, at).is_err());
    let foreign = Lab::for_domain("elsewhere.example");
    assert!(
        foreign
            .broker
            .matches_managed_stop(&barrier, floor, at)
            .is_err()
    );
    assert_eq!(
        b.managed_stop_counts(&l.owner, &id(76)).unwrap().1,
        Counts::control_only(0, 2).unwrap()
    );
}
pub(super) fn acknowledge(l: &Lab, n: u8) {
    l.broker.transact(|db|{
        assert_eq!(db.execute(
            "UPDATE owner_devices SET closed_through=stop_revision WHERE id=?1 AND revoked_s IS NULL",
            [id(n)])?,1);
        Ok(())
    }).unwrap();
}

#[test]
fn acknowledgements_and_dual_evidence_survive_independently_across_two_stops() {
    let l = Lab::new();
    let (plan, p) = pool(&l, 2, 8);
    let b = &l.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    stop(&l, 76, BASE + 211);
    let group = stored(&l, 76).unwrap().1;
    let first = &group[0].0;
    let second = &group[1].0;
    assert_eq!(
        b.managed_stop_barrier(&first.host, &id(76)).unwrap(),
        (first.clone(), group[0].1, BASE + 211)
    );
    let pending = proof(first, 1, Stage::Interrupting, BASE + 212, "", "");
    let send =
        |b: &Broker, proof: &Proof, at| b.record_stop_at(&first.host, &id(76), proof, || BASE + at);
    let counts = |b: &Broker| b.managed_stop_counts(&l.owner, &id(76)).unwrap().1;
    assert!(send(b, &pending, 214).is_err());
    acknowledge(&l, 1);
    assert!(send(b, &pending, 214).unwrap());
    assert_eq!(counts(b).interruption_pending, 1);
    let exited = proof(first, 1, Stage::Exited, BASE + 225, &h.body.exit, "");
    assert!(send(b, &exited, 225).is_err());
    assert!(send(b, &exited, 226).unwrap());
    assert!(!send(b, &pending, 227).unwrap());
    let back = proof(
        first,
        1,
        Stage::Returned,
        BASE + 227,
        &h.body.exit,
        &h.body.reference(),
    );
    assert!(send(b, &back, 229).is_err());
    assert_eq!(counts(b).handback_confirmed, 0);
    assert!(b.reconcile_at(&h, Some(&s), || BASE + 230).unwrap());
    let fake = proof(
        first,
        1,
        Stage::Returned,
        BASE + 231,
        &h.body.exit,
        &hash(87),
    );
    assert!(send(b, &fake, 233).is_err());
    assert!(send(b, &back, 234).unwrap());
    acknowledge(&l, 2);
    let restart = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert!(!send(&restart, &back, 235).unwrap());
    assert_eq!(
        counts(&restart),
        Counts {
            total: 2,
            intake_closed: 2,
            execution_confirmed: 1,
            interruption_pending: 0,
            exit_unconfirmed: 1,
            idle: 0,
            handback_confirmed: 1
        }
    );
    let idle = proof(second, 2, Stage::Idle, BASE + 235, &hash(88), "");
    assert!(send(b, &idle, 237).is_err());
    stop(&l, 77, BASE + 240);
    acknowledge(&l, 2);
    assert!(
        b.record_stop_at(&second.host, &id(77), &idle, || BASE + 241)
            .is_err()
    );
    assert!(
        b.record_stop_at(&second.host, &id(76), &idle, || BASE + 241)
            .unwrap()
    );
    assert_eq!(counts(&restart).execution_confirmed, 2);
    assert_eq!(counts(&restart).idle, 1);
    assert_eq!(counts(&restart).handback_confirmed, 1);
    assert_eq!(
        b.managed_stop_counts(&l.owner, &id(77)).unwrap().1,
        Counts::control_only(1, 2).unwrap()
    );
    b.transact(|db| {
        db.execute(
            "UPDATE managed_stop_proofs SET evidence=x'7b7d' WHERE request=?1",
            [id(76)],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(restart.managed_stop_counts(&l.owner, &id(76)).is_err());
    assert!(send(&restart, &back, 245).is_err());
}
