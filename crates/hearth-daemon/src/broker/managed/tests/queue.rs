use super::*;
use hearth_client::{
    auth::manifest_payload,
    managed::{ApprovedJob, Order, OrderRuntime, OwnerPlan, Policy, Role, scope},
};

pub(super) fn prepare(lab: &Lab, count: u8, items: u32) -> (OwnerPlan, Vec<Policy>) {
    writers(
        lab,
        count,
        items,
        OrderRuntime::Single(crate::MlxRuntime::reference()),
    )
}

pub(super) fn writers(
    lab: &Lab,
    count: u8,
    items: u32,
    runtime: OrderRuntime,
) -> (OwnerPlan, Vec<Policy>) {
    sized_writers(lab, count, items, runtime, 4)
}

pub(super) fn sized_writers(
    lab: &Lab,
    count: u8,
    items: u32,
    runtime: OrderRuntime,
    size: u32,
) -> (OwnerPlan, Vec<Policy>) {
    let b = &lab.broker;
    let hosts: Vec<_> = (1..=count)
        .map(|n| {
            let (pin, proof) = lab.install(n);
            b.enroll_execution_at(&pin, &proof, || BASE + 2).unwrap();
            pin
        })
        .collect();
    let devices: Vec<_> = hosts.iter().map(|h| h.device.clone()).collect();
    let salt = id(81);
    let scope = scope(&lab.owner, &devices, &salt).unwrap();
    let runtimes = match &runtime {
        OrderRuntime::Single(r) => serde_json::to_string(std::slice::from_ref(r)).unwrap(),
        OrderRuntime::ByOffer(pins) | OrderRuntime::Isolated { isolated: pins } => {
            serde_json::to_string(pins).unwrap()
        }
    };
    let controller = &lab.owner.guild.key;
    let member = &lab.owner.key;
    let manifest = format!(
        r#"api_version = "hearth/v1alpha2"
kind = "AsyncJob"

[metadata]
name = "Owner rehearsal"
author = "github:alice"
guild = "home.example"
license = "Apache-2.0"

[artifact]
publish_target = "hf://datasets/alice/outputs"
publication_deadline_hours = 48

[workload]
primitive = "eval.shard"
runtimes = {runtimes}
model_uri = "hf://alice/model"
model_revision = "1010101010101010101010101010101010101010"
dataset_uri = "hf://datasets/alice/items@1111111111111111111111111111111111111111/eval.jsonl"
dataset_sha256 = "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f"
dataset_items = {items}

[scheduling]
shard_size = {size}
min_vram_gb = 2
ncu_per_shard = 1.25
spot_check_rate = 1.0
audit = "likelihood"

[scheduling.assignment]
mode = "named"
device_scope = "{scope}"
score_guilds = []

[[scheduling.assignment.writers]]
guild = {{ domain = "home.example", key = "{controller}" }}
member = "github:alice@home.example"
key = "{member}"
"#
    );
    let signature = key(2).sign(&manifest_payload("home.example", &manifest));
    let job = ApprovedJob::verify(&manifest, &signature, &lab.owner).unwrap();
    let mut offers = vec![];
    let mut policies = vec![];
    for (n, host) in (1..=count).zip(hosts) {
        let (mut policy, s) = consent::permission(&host, n, 1);
        policy.runtime = match &runtime {
            OrderRuntime::Single(r) => r.clone(),
            OrderRuntime::ByOffer(pins) | OrderRuntime::Isolated { isolated: pins } => {
                pins[(n - 1) as usize].clone()
            }
        };
        policy.model = job.model().into();
        let mut o = s.body;
        o.policy = policy.digest().unwrap();
        let offer = o.sign(&key(n + 3)).unwrap();
        b.record_permission_at(&policy, &offer, || BASE + 100)
            .unwrap();
        policies.push(policy);
        offers.push(offer);
    }
    let order = Order {
        provider: lab.owner.clone(),
        requester: lab.owner.clone(),
        job: job.id().into(),
        manifest: job.digest().into(),
        role: Role::Generate,
        runtime,
        limit: u32::from(count),
        generation: 1,
        id: id(220),
        issued: BASE + 150,
        expires: BASE + 800_000,
        offers: offers.iter().map(|o| o.body.reference()).collect(),
    }
    .sign_for(&key(2), &job, &offers, Some(&salt), &policies)
    .unwrap();
    (
        OwnerPlan {
            manifest,
            signature,
            salt,
            order,
            offers,
        },
        policies,
    )
}

fn slots(b: &Broker) -> Vec<String> {
    b.transact(|db| {
        let mut q = db.prepare("SELECT slot FROM managed_slots ORDER BY shard")?;
        Ok(q.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    })
    .unwrap()
}

#[test]
fn retry_and_rotation_preserve_shards_and_never_reactivate_a_retired_order() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, _) = prepare(&lab, 2, 16);
    assert!(
        b.enqueue_at(&plan, || {
            assert!(b.db.try_lock().is_err());
            BASE + 800_000
        })
        .is_err()
    );
    assert!(slots(b).is_empty());
    assert!(b.enqueue_at(&plan, || BASE + 155).unwrap());
    let first = slots(b);
    assert_eq!(first.len(), 4);
    let mut new = plan.clone();
    new.order.body.id = id(221);
    new.order.body.issued = BASE + 199;
    new.order.body.generation = 3;
    new.order = new.order.body.sign(&key(2)).unwrap();
    assert!(b.enqueue_at(&new, || BASE + 200).is_err());
    new.order.body.generation = 2;
    new.order = new.order.body.sign(&key(2)).unwrap();
    assert!(b.enqueue_at(&new, || BASE + 200).unwrap());
    let cfg = b.config.clone();
    drop(lab.broker);
    let b = Broker::open(cfg).unwrap().with_device_control().unwrap();
    for p in [&plan, &new] {
        assert!(!b.enqueue_at(p, || BASE + 910_000).unwrap());
    }
    assert_eq!(first, slots(&b));
    b.transact(|db| {
        let current: u32 = db.query_row(
            "SELECT generation FROM managed_orders WHERE retired_ms IS NULL",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(current, 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn every_device_must_still_be_approved_and_every_shard_must_fit() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = prepare(&lab, 2, 16);
    let mut edited = plan.clone();
    edited.offers.pop();
    assert!(b.enqueue_at(&edited, || BASE + 155).is_err());
    b.withdraw_permission_at(&p[1].host, &plan.offers[1].body.reference(), || BASE + 160)
        .unwrap();
    assert!(b.enqueue_at(&plan, || BASE + 170).is_err());
    assert!(slots(b).is_empty());
    let large = Lab::new();
    let (plan, _) = prepare(&large, 1, 40001);
    assert!(large.broker.enqueue_at(&plan, || BASE + 170).is_err());
    assert!(slots(&large.broker).is_empty());
}

#[test]
fn an_isolated_order_is_distinct_even_before_the_owner_admission_exists() {
    let l = Lab::new();
    let (plan, policies) = prepare(&l, 1, 8);
    let mut isolated = plan.clone();
    let mut order = isolated.order.body.clone();
    order.runtime = OrderRuntime::Isolated {
        isolated: vec![policies[0].runtime.clone()],
    };
    assert_ne!(order.reference(), isolated.order.body.reference());
    let mut encoded = serde_json::to_value(&order.runtime).unwrap();
    assert_eq!(encoded["isolated"][0], policies[0].runtime);
    assert_eq!(
        serde_json::from_value::<OrderRuntime>(encoded.clone()).unwrap(),
        order.runtime
    );
    assert!(serde_json::from_value::<String>(encoded.clone()).is_err());
    assert!(serde_json::from_value::<Vec<String>>(encoded.clone()).is_err());
    encoded["other"] = serde_json::json!(1);
    assert!(serde_json::from_value::<OrderRuntime>(encoded).is_err());
    isolated.order.body = order.clone();
    assert!(isolated.verified().is_none());
    isolated.order = order
        .sign_for(
            &key(2),
            &plan.verified().unwrap(),
            &plan.offers,
            Some(&plan.salt),
            &policies,
        )
        .unwrap();
    assert!(isolated.verified().is_some());
    assert!(l.broker.enqueue_at(&isolated, || BASE + 170).is_err());
    assert!(slots(&l.broker).is_empty());
    let mut changed = isolated;
    changed.order.body.runtime = plan.order.body.runtime.clone();
    assert!(changed.verified().is_none());
    assert!(l.broker.enqueue_at(&plan, || BASE + 175).unwrap());
}
