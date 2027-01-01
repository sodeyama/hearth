use super::ticket::{host, key};
use super::*;
use chrono::Utc;
use hearth_client::{
    Credentials,
    auth::manifest_payload,
    control::{OwnerClient, Reporter},
    device::Command,
    document::Record,
    managed::{
        ApprovedJob, Binding, Disposition, Enrollment, Offer, Order, OrderRuntime, OwnerPlan,
        Policy, Poll, PoolHold, Registration, Request, Role, scope,
    },
};
use hearth_core::Identity;
use hearth_daemon::{Broker, GuildConfig, MlxRuntime, create_missing_broker_key, serve};
use std::sync::Arc;
use tokio::net::TcpListener;

fn now() -> i64 {
    Utc::now().timestamp_millis()
}
fn id(n: u8) -> String {
    hex::encode([n; 16])
}

fn nvidia_pool() -> [u8; 32] {
    let path = PathBuf::from(std::env::var_os("HEARTH_WORKER_DATA").unwrap()).join("nvidia.pool");
    let pin = std::fs::read_to_string(path).expect("install the private pool pin before the trial");
    let pin = pin.strip_suffix('\n').unwrap_or(&pin);
    assert!(hearth_core::names::is_lower_hex(pin, 64));
    let pool = hex::decode(pin).unwrap().try_into().unwrap();
    assert!(pool != [0; 32]);
    pool
}

fn comparison(draft: String, _: &std::path::Path) -> String {
    const TEMPLATE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../hearth-client/src/managed/tests/gpu.toml"
    ));
    let marker = "[scheduling.assignment]";
    let inputs = TEMPLATE.split_once(marker).unwrap().0;
    let assignment = draft.split_once(marker).unwrap().1;
    format!("{inputs}{marker}{assignment}")
}

mod admission;
mod capacity;
mod evidence;
mod gate;
mod intents;
mod observe;
mod stops;
mod terminal;

struct Pilot {
    home: Arc<Broker>,
    plan: OwnerPlan,
    nodes: Vec<Node>,
    outside: Vec<String>,
    _dir: TempDir,
}

struct Node {
    n: u8,
    proof: Registration,
    enrolled: i64,
    consent: Policy,
    local: Local,
}

impl Pilot {
    async fn open(count: u8) -> Self {
        Self::new(count, false).await
    }

    async fn new(count: u8, labels: bool) -> Self {
        Self::with_manifest(count, labels, |body, _| body).await
    }

    async fn with_manifest(
        count: u8,
        labels: bool,
        inputs: impl FnOnce(String, &Path) -> String,
    ) -> Self {
        Self::with_writers(
            &vec![(MlxRuntime::reference(), 4); count as usize],
            labels,
            inputs,
        )
        .await
    }

    async fn with_writers(
        writers: &[(String, u32)],
        labels: bool,
        inputs: impl FnOnce(String, &Path) -> String,
    ) -> Self {
        Self::with_selection(writers, writers.len(), labels, None, inputs).await
    }

    async fn with_selection(
        writers: &[(String, u32)],
        selected: usize,
        labels: bool,
        nvidia: Option<[u8; 32]>,
        inputs: impl FnOnce(String, &Path) -> String,
    ) -> Self {
        Self::stage(writers, selected, labels, nvidia, inputs, true).await
    }

    async fn stage(
        writers: &[(String, u32)],
        selected: usize,
        labels: bool,
        nvidia: Option<[u8; 32]>,
        inputs: impl FnOnce(String, &Path) -> String,
        enqueue: bool,
    ) -> Self {
        assert!(selected > 0 && selected <= writers.len());
        let count = u8::try_from(writers.len()).unwrap();
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("home");
        let mut cfg: GuildConfig =
            toml::from_str("domain='home.example'\ndata_dir='.'\napproved_runtimes=[]").unwrap();
        let runtimes: Vec<_> = writers[..selected].iter().map(|(r, _)| r.clone()).collect();
        cfg.approved_runtimes = runtimes.clone();
        cfg.approved_runtimes.sort();
        cfg.approved_runtimes.dedup();
        let allowed = serde_json::to_string(&cfg.approved_runtimes).unwrap();
        let runtime = if !enqueue {
            OrderRuntime::Isolated { isolated: runtimes }
        } else if cfg.approved_runtimes.len() == 1 {
            OrderRuntime::Single(runtimes[0].clone())
        } else {
            OrderRuntime::ByOffer(runtimes)
        };
        cfg.data_dir = data_dir.clone();
        std::fs::create_dir(&data_dir).unwrap();
        let controller = create_missing_broker_key(&data_dir).unwrap().public_key();
        let home = Arc::new(Broker::open(cfg).unwrap().with_device_control().unwrap());
        let identity = Identity::new("github:alice", "home.example", key(2).public_key());
        home.add_member(identity.clone(), Utc::now()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let client = OwnerClient::new(
            &url,
            &controller,
            Credentials {
                identity,
                key: key(2),
            },
        )
        .unwrap();
        let (stop, done) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(home.clone(), listener, async {
            let _ = done.await;
        }));
        let mut pins = vec![];
        for n in 1..=count {
            let mut pin = host();
            pin.owner.guild.key = controller.clone();
            pin.device.target.id = id(n);
            pin.device.execution = key(n + 10).public_key();
            pin.enforcer = key(n + 20).public_key();
            let simulated = [n + 30; 32];
            let pool = if writers[usize::from(n) - 1].0 == hearth_daemon::VllmRuntime::reference() {
                nvidia.unwrap_or(simulated)
            } else {
                simulated
            };
            pin.pool = hex::encode(pool);
            pin.instance = id(n + 40);
            let control = key(n + 50);
            let pairing = hearth_client::device::Pairing::issue(
                &pin.owner.member,
                &controller,
                pin.device.target.clone(),
                &id(n + 60),
                &control,
                now() / 1000 - 1,
            )
            .unwrap();
            client
                .send(Command::Confirm {
                    pairing: Box::new(pairing.clone()),
                })
                .await
                .unwrap();
            Reporter::new(&url, &pairing, control)
                .unwrap()
                .report(1, 0)
                .await
                .unwrap();
            pin.device.pairing = pairing.fingerprint();
            let issued = now();
            let binding = Binding {
                host: pin.clone(),
                control: pairing.device_key.clone(),
                id: id(n + 70),
                issued,
                expires: issued + 600_000,
            }
            .sign(&key(n + 10))
            .unwrap();
            let approval = Enrollment {
                binding: binding.body.reference(),
                issued,
            }
            .sign(&key(2))
            .unwrap();
            let proof = Registration {
                pairing,
                binding,
                approval,
            };
            home.enroll_execution(&pin, &proof).unwrap();
            let enrolled = home.enrollment_time(&pin, &proof).unwrap();
            pins.push((pin, proof, enrolled));
        }
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        let owner = pins[0].0.owner.clone();
        let member = &owner.key;
        let salt = id(80);
        let devices: Vec<_> = pins[..selected]
            .iter()
            .map(|(p, _, _)| p.device.clone())
            .collect();
        let scope = scope(&owner, &devices, &salt).unwrap();
        let items = 16;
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
runtimes = {allowed}
model_uri = "hf://alice/model"
model_revision = "1010101010101010101010101010101010101010"
dataset_uri = "hf://datasets/alice/items@1111111111111111111111111111111111111111/eval.jsonl"
dataset_sha256 = "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f"
dataset_items = {items}

[scheduling]
shard_size = 4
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
        let manifest = if labels {
            let body = "{\"target\":42}\n".repeat(items);
            let hash = hearth_client::auth::sha256_hex(body.as_bytes());
            let cache = data_dir.join("datasets");
            std::fs::create_dir_all(&cache).unwrap();
            std::fs::write(cache.join(format!("{hash}.jsonl")), body).unwrap();
            manifest.replace(&"0f".repeat(32),&hash).replace("[scheduling]",
                "verifier = { name = \"hearth.verifiers.numeric_answer_v1\", answer_field = \"target\" }\n\n[scheduling]")
        } else {
            manifest
        };
        let manifest = inputs(manifest, &data_dir);
        let signature = key(2).sign(&manifest_payload("home.example", &manifest));
        let job = ApprovedJob::verify(&manifest, &signature, &owner).unwrap();
        let begins = now();
        let expires = begins + 500_000;
        let mut nodes = vec![];
        let mut offers = vec![];
        for (n, (pin, proof, enrolled)) in (1..=count).zip(pins) {
            let (writer, memory) = &writers[usize::from(n) - 1];
            let consent = Policy {
                host: pin.clone(),
                requester: owner.clone(),
                role: Role::Generate,
                primitive: job.workload().primitive,
                runtime: writer.clone(),
                model: job.model().into(),
                memory_gib: *memory,
                slots: 1,
                revision: 1,
                local_barrier: 1,
                stop_revision: 0,
                begins,
                ends: expires,
            };
            let offer = Offer {
                owner: owner.clone(),
                device: pin.device.clone(),
                instance: pin.instance.clone(),
                local_barrier: 1,
                stop_revision: 0,
                consent_revision: 1,
                policy: consent.digest().unwrap(),
                id: id(n + 90),
                issued: begins,
                expires,
            }
            .sign(&key(n + 10))
            .unwrap();
            home.record_permission(&consent, &offer).unwrap();
            offers.push(offer);
            let pool = Pool {
                physical: hex::decode(&pin.pool).unwrap().try_into().unwrap(),
                enforcer: hex::decode(&pin.enforcer[8..]).unwrap().try_into().unwrap(),
                ..POOL
            };
            let local = Local {
                root: dir.path().join(format!("pool-{n}")),
                authority: Some(pool),
                observed: None,
                at: Sample {
                    unix_ms: begins,
                    monotonic_ms: 0,
                    error_ms: 0,
                    wake_generation: 1,
                },
            };
            Book::provision(&local).unwrap();
            nodes.push(Node {
                n,
                proof,
                enrolled,
                consent,
                local,
            });
        }
        let outside = offers.split_off(selected);
        let order = Order {
            provider: owner.clone(),
            requester: owner,
            job: job.id().into(),
            manifest: job.digest().into(),
            runtime,
            role: Role::Generate,
            limit: selected as u32,
            generation: 1,
            id: id(100),
            issued: now(),
            expires,
            offers: offers.iter().map(|o| o.body.reference()).collect(),
        }
        .sign_for(
            &key(2),
            &job,
            &offers,
            Some(&salt),
            &nodes[..selected]
                .iter()
                .map(|n| n.consent.clone())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let plan = OwnerPlan {
            manifest,
            signature,
            salt,
            order,
            offers,
        };
        if enqueue {
            home.enqueue_own(&plan).unwrap();
        }
        let mut lab = Self {
            home,
            plan,
            nodes,
            _dir: dir,
            outside: outside.iter().map(|o| o.body.reference()).collect(),
        };
        if enqueue {
            lab.poll_outside(|_, _, _| {});
        }
        lab
    }

    fn poll_outside(&mut self, mut first: impl FnMut(&Broker, &Node, &Request)) {
        for (node, offer) in self.nodes[self.plan.offers.len()..]
            .iter_mut()
            .zip(&self.outside)
        {
            let (mut book, held, req) = node.reserve_offer(offer.clone(), 1);
            first(&self.home, node, &req);
            let reply = self.home.poll_managed(&req).unwrap();
            assert_eq!(
                reply.answer.body.outcome,
                hearth_client::managed::Outcome::Waiting
            );
            assert!(reply.award.is_none());
            assert_eq!(self.home.poll_managed(&req).unwrap(), reply);
            let r = held.reservation();
            let target = book.target(r).unwrap();
            assert_eq!((target.attempt, target.unit), (None, None));
            let exit = Exit {
                target,
                ending: Ending::NeverStarted,
                proof: [67; 32],
            };
            let mut host = evidence::custodian(node, exit);
            assert_eq!(book.record_exit(r, &host).unwrap(), exit);
            book.hand_back(r, &mut host).unwrap();
            assert!(book.outstanding().unwrap().is_none());
            eprintln!("unselected poll returned waiting without a grant");
        }
    }
}

impl Node {
    fn poll(
        &mut self,
        home: &Broker,
        plan: &OwnerPlan,
        seq: u8,
    ) -> (Book, Hold, Request, Disposition) {
        let (book, held, request) = self.reserve_for(plan, seq);
        let reply = home.poll_managed(&request).unwrap();
        self.confirm(plan, &request, &reply);
        (book, held, request, reply)
    }
    fn reserve_for(&mut self, plan: &OwnerPlan, seq: u8) -> (Book, Hold, Request) {
        self.reserve_offer(plan.offers[usize::from(self.n) - 1].body.reference(), seq)
    }

    fn reserve_offer(&mut self, offer: String, seq: u8) -> (Book, Hold, Request) {
        let booking = self.proposal(seq, 300_000);
        let mut local = self.local.clone();
        local.observed = Some(booking);
        local.at.unix_ms = booking.begins_ms;
        local.at.monotonic_ms = 0;
        self.take(offer, seq, booking, &local)
    }
    fn proposal(&self, seq: u8, span: i64) -> Reservation {
        let n = self.n;
        let host = &self.consent.host;
        let issued = now();
        Reservation {
            pool: self.local.authority.unwrap(),
            holder: Holder::from_host(host).unwrap(),
            ticket: [seq + n * 10; 16],
            epoch: i64::from(seq),
            begins_ms: issued,
            ends_ms: issued + span,
        }
    }
    fn take(
        &mut self,
        offer: String,
        seq: u8,
        booking: Reservation,
        source: &impl Enforcer,
    ) -> (Book, Hold, Request) {
        let n = self.n;
        let host = &self.consent.host;
        let issued = booking.begins_ms;
        self.local.at.unix_ms = issued;
        self.local.at.monotonic_ms = 0;
        self.local.observed = Some(booking);
        let mut book = Book::open(&self.local).unwrap();
        let held = book
            .reserve(booking.holder, booking, BUDGET, source)
            .unwrap();
        let hold = PoolHold {
            host: host.clone(),
            offer: offer.clone(),
            reservation: booking.commitment(),
            epoch: booking.epoch,
            memory_gib: self.consent.memory_gib,
            issued,
            expires: booking.ends_ms,
        }
        .sign(&key(n + 20))
        .unwrap();
        let poll = Poll {
            home: host.owner.guild.clone(),
            target: host.device.target.clone(),
            offer,
            hold: hold.body.reference(),
            id: id(seq),
            issued,
        }
        .sign(&key(n + 10))
        .unwrap();
        let request = Request { hold, poll };
        (book, held, request)
    }

    fn confirm(&mut self, plan: &OwnerPlan, request: &Request, reply: &Disposition) {
        let issued = request.hold.body.issued;
        assert_eq!(
            reply.answer.body.outcome,
            hearth_client::managed::Outcome::Granted
        );
        assert!(reply.verify_own(plan, &self.consent, request).is_some());
        let at = now();
        self.local.at.unix_ms = at;
        self.local.at.monotonic_ms = (at - issued) as u64;
    }
}

#[tokio::test]
async fn each_device_gets_its_own_writer_when_the_second_device_polls_first() {
    let pins = [
        (MlxRuntime::reference(), 4),
        (hearth_daemon::VllmRuntime::reference(), 12),
        (MlxRuntime::reference(), 4),
    ];
    let mut lab = Pilot::with_selection(&pins, 2, false, None, |text, _| text).await;
    let plan = lab
        .home
        .owner_plan(
            &lab.plan.order.body.provider,
            &lab.plan.order.body.reference(),
        )
        .unwrap();
    assert_eq!(lab.plan, plan);
    for i in [1, 0] {
        let node = &mut lab.nodes[i];
        let (_, _, r, d) = node.poll(&lab.home, &plan, 1);
        let a = d.award.as_ref().unwrap();
        assert_eq!(a.task.shard, 1 - i as u32);
        assert_eq!(a.task.runtime, pins[i].0);
        assert_eq!(a.grant.body.offer, plan.order.body.offers[i]);
        assert_eq!(lab.home.poll_managed(&r).unwrap(), d);
        let mut other = node.consent.clone();
        other.runtime = pins[1 - i].0.clone();
        assert!(d.verify_own(&plan, &other, &r).is_none());
        assert!(lab.home.current_assignment(&plan, &other, &r, &d).is_err());
        let mut switched = plan.clone();
        let OrderRuntime::ByOffer(choices) = &mut switched.order.body.runtime else {
            panic!()
        };
        choices.swap(0, 1);
        switched.order = switched.order.body.sign(&key(2)).unwrap();
        assert!(switched.verified().is_some());
        assert!(lab.home.enqueue_own(&switched).is_err());
    }
}

#[tokio::test]
async fn actual_device_registration_and_report_precede_a_private_allocation() {
    let mut pilot = Pilot::open(2).await;
    for (i, node) in pilot.nodes.iter_mut().enumerate() {
        let (_book, held, r, d) = node.poll(&pilot.home, &pilot.plan, 1);
        let device = pilot
            .home
            .current_assignment(&pilot.plan, &node.consent, &r, &d)
            .unwrap();
        assert!(
            node.proof
                .matches(&node.consent.host, &device, node.enrolled)
        );
        assert!(held.reservation().matches(&r.hold.body));
        assert_eq!(d.award.unwrap().task.shard, i as u32);
    }
}
