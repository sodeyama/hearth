use super::{
    journal::time,
    registry::{Lab, START, instant},
    worker::Worker,
};
use hearth_client::api::LeaseRequest;
use hearth_core::{Identity, SecretKey, WorkloadPrimitive};

#[test]
fn only_independent_matching_members_enter_the_existing_audit_pool() {
    let lab = Lab::new();
    let approved = crate::RunnerKind::DryRun.reference();
    let mut worker = Worker::enroll(&lab, 1, 1, 1, START);
    let trial = lab.consent(&mut worker, 1, 1, time(0));
    let now = instant(START);
    let register = |name: &str, seed| {
        let key = SecretKey::from_seed([seed; 32]);
        let person = Identity::new(
            format!("github:{name}"),
            lab.pin.guild.clone(),
            key.public_key(),
        );
        lab.broker.add_member(person.clone(), now).unwrap();
        (person.canonical_id(), key)
    };
    let record = |owner: &str, runtime: &str, gb, primitive, stamp| {
        let offer = LeaseRequest {
            runtimes: vec![runtime.into()],
            vram_gb: gb,
            primitives: vec![primitive],
        };
        lab.transact(|db| {
            crate::store::save_offer(
                db,
                owner,
                &offer,
                stamp - chrono::Duration::hours(24),
                stamp,
            )
            .unwrap()
        });
    };
    let kind = WorkloadPrimitive::EvalShard;
    record(&lab.pin.owner, &approved, 16, kind, now);
    let (outsider, key) = register("other", 14);
    let (small, _) = register("small", 15);
    let (old, _) = register("old", 16);
    record(&outsider, &approved, 16, WorkloadPrimitive::DataSynth, now);
    record(&outsider, "unsupported", 16, kind, now);
    record(&small, &approved, 4, kind, now);
    record(&old, &approved, 16, kind, now - chrono::Duration::hours(24));
    assert_eq!(lab.independent(), 0);
    let mut wrong = lab.order(1, &[&trial], time(0)).body;
    wrong.authority.owner = outsider.clone();
    wrong.authority.member = key.public_key();
    use super::wire::Record;
    assert!(lab.submit(&wrong.sign(&key), time(0)).is_none());
    for (i, member) in [outsider, small, old].iter().enumerate() {
        record(member, &approved, 8, kind, now);
        assert_eq!(lab.independent(), i + 1);
    }
    let mut second = Worker::enroll(&lab, 2, 1, 2, START);
    let before = lab.accounts();
    lab.consent(&mut second, 2, 2, time(0));
    assert_eq!(lab.accounts(), before);
    assert_eq!(lab.independent(), 3);
}
