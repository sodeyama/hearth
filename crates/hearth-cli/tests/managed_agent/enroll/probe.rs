use super::*;
use hearth_cli::setup::{
    enrollment::execution::screen::WorkerReview,
    reservations::{Access, Book, Conditions, Enforcer, Id, Pool, Reservation, Selection, Thermal},
};
use hearth_client::{
    device::Response,
    managed::{Policy, Registration, Role as Purpose},
};
use hearth_core::{WorkloadPrimitive, execution::Sample};
use hearth_daemon::MlxRuntime;

struct Probe<'a> {
    root: &'a Path,
    pool: Pool,
}
impl Enforcer for Probe<'_> {
    fn host_directory(&self) -> &Path {
        self.root
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        Some(self.pool)
    }
    fn live(&self, _: Id) -> Option<(Reservation, Sample)> {
        None
    }
}

pub(super) fn worker(url: &str) -> Profile {
    let days = json!([1, 2, 3, 4, 5, 6, 7]);
    Profile {
        roles: [Role::Worker].into(),
        settings: [
            ("worker.broker".into(), json!(url)),
            (
                "worker.runtimes".into(),
                json!([{"runner":"mlx-lm","reference":MlxRuntime::reference()}]),
            ),
            ("worker.primitives".into(), json!(["eval.shard"])),
            (
                "worker.recipients".into(),
                json!(["github:alice@home.example"]),
            ),
            (
                "worker.schedule".into(),
                json!([{"days":days,"start":"00:00","end":"12:00","utc_offset_minutes":0},
            {"days":days,"start":"12:00","end":"00:00","utc_offset_minutes":0}]),
            ),
            ("worker.daily_minutes".into(), json!(20)),
            ("worker.reservation".into(), json!("dedicated")),
            ("worker.memory_budget_mib".into(), json!(4096)),
            ("worker.load_limit".into(), json!(50)),
            ("worker.vram_gb".into(), json!(4)),
        ]
        .into(),
    }
}

pub(super) async fn conditions(
    db: &mut Store,
    client: &OwnerClient,
    pin: &Host,
    proof: &Path,
    controller: &Broker,
    recorded: Option<i64>,
) {
    let Response::Inventory { devices } = client.send(Control::List).await.unwrap() else {
        panic!()
    };
    let device = &devices[0];
    let registration: Registration = hearth_client::document::read(proof).unwrap();
    let pool = Pool {
        physical: [0x59; 32],
        enforcer: hex::decode(&pin.enforcer[8..]).unwrap().try_into().unwrap(),
        access: Access::Dedicated,
    };
    let enrolled_ms = recorded.unwrap_or(registration.approval.body.issued);
    let root = db.root.join(if recorded.is_some() {
        "slot"
    } else {
        "pending"
    });
    let source = Probe { root: &root, pool };
    Book::provision(&source).unwrap();
    let mut book = Book::open(&source).unwrap();
    let policy = Policy {
        host: pin.clone(),
        requester: pin.owner.clone(),
        role: Purpose::Generate,
        primitive: WorkloadPrimitive::EvalShard,
        runtime: MlxRuntime::reference(),
        model: "07".repeat(32),
        memory_gib: 4,
        slots: 1,
        revision: 1,
        local_barrier: 0,
        stop_revision: 0,
        begins: enrolled_ms,
        ends: enrolled_ms + 120_000,
    };
    let digest = policy.digest().unwrap();
    let selection = Selection {
        pin,
        terms: &policy,
        digest: &digest,
        profile_revision: 3,
        access: pool.access,
    };
    let key = seed(3);
    let worker = WorkerReview {
        name: "worker",
        registration: &registration,
        controller,
        device,
        selection,
        key: &key,
    };
    let at = Sample {
        unix_ms: chrono::Utc::now().timestamp_millis(),
        monotonic_ms: 2000,
        error_ms: 0,
        wake_generation: 7,
    };
    let profile = hearth_cli::setup::store::load(&db.conn, "worker", None)
        .unwrap()
        .1;
    book.approve_pool_profiles(&source, 0, 0, &[&profile], at)
        .unwrap();
    let c = Conditions {
        measured: at,
        expires_ms: at.unix_ms + 500,
        idle: Some(true),
        external_power: Some(true),
        thermal: Some(Thermal::Nominal),
        load_percent: Some(10),
        available_mib: Some(4096),
        other_slots: Some(0),
        installed: Some(&policy.runtime),
    };
    let mut check = |d: &WorkerReview<'_>, conditions: Conditions<'_>| {
        d.evaluate(db, &mut book, None, conditions, || at)
    };
    if recorded.is_none() {
        assert!(check(&worker, c).is_err());
        return;
    }
    assert!(check(&worker, c).unwrap() <= c.expires_ms);
    assert!(
        check(
            &worker,
            Conditions {
                idle: Some(false),
                ..c
            }
        )
        .is_err()
    );
    let new_key = seed(6);
    assert!(
        check(
            &WorkerReview {
                key: &new_key,
                ..worker
            },
            c
        )
        .is_err()
    );
    let mut stopped = device.clone();
    stopped.stop_revision = 1;
    assert!(
        check(
            &WorkerReview {
                device: &stopped,
                ..worker
            },
            c
        )
        .is_err()
    );
    let mut next = device.clone();
    next.target.generation += 1;
    assert!(
        check(
            &WorkerReview {
                device: &next,
                ..worker
            },
            c
        )
        .is_err()
    );
    let mut old = device.clone();
    old.last_seen = None;
    assert!(
        check(
            &WorkerReview {
                device: &old,
                ..worker
            },
            c
        )
        .is_err()
    );
    assert!(check(&worker, c).is_ok());
    assert!(book.outstanding().unwrap().is_none());
    let mut count = 0;
    assert!(
        worker
            .evaluate(db, &mut book, None, c, || {
                count += 1;
                Sample {
                    wake_generation: if count > 1 { 8 } else { 7 },
                    ..at
                }
            })
            .is_err()
    );
    db.conn.execute("INSERT INTO revisions(name,revision,body) SELECT name,4,body FROM revisions WHERE name='worker' AND revision=3",[]).unwrap();
    assert!(worker.evaluate(db, &mut book, None, c, || at).is_err());
}
