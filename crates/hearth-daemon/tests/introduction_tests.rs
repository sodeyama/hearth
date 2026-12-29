mod home;
use hearth_client::{
    introduction::{Application, Choice, DAY, Guild, Record},
    invitation::Endpoint,
};
use hearth_core::SecretKey;
use home::{bob, eve, guild, guild_with, manifest, t0};
use std::time::Instant;

fn partner(index: u8, key: String) -> Endpoint {
    let domain = format!("test{index}.example");
    Endpoint {
        origin: format!("https://{domain}/"),
        guild: Guild { domain, key },
    }
}
const LOCAL: &str = "https://guild.home.example/";

#[test]
fn neither_legacy_leases_nor_their_receipts_can_share_a_key_with_an_introduction() {
    for complete in [false, true] {
        let h = guild(4);
        h.submit(&manifest("keys", 4));
        let worker = bob();
        let proposal = || {
            h.broker
                .propose_introduction(LOCAL.into(), partner(1, worker.key.public_key()))
        };
        let lease = h.lend(&worker, t0()).unwrap();
        assert!(proposal().is_err());
        if complete {
            h.finish(&worker, &lease, t0());
            assert!(proposal().is_err());
        } else {
            h.give_up(&worker.holder(), &lease, t0());
            proposal().unwrap();
        }
    }
    let h = guild(4);
    h.submit(&manifest("reverse", 4));
    h.broker
        .propose_introduction(LOCAL.into(), partner(2, bob().key.public_key()))
        .unwrap();
    assert!(h.try_lend(&bob(), t0()).is_err());
    assert!(h.lend(&eve(), t0()).is_some());
}

#[test]
#[ignore = "measure operator decisions with 10000 open shards"]
fn measure_introductions_on_a_busy_broker() {
    let h = guild_with(0, |c| c.policy.overdraft_limit_ncu = -100_000.0);
    h.submit(&manifest("busy", 10_000));
    let open = || h.read::<u32>("SELECT COUNT(*) FROM shards WHERE phase='primary'");
    assert_eq!(open(), 10_000);
    let broker = &h.broker;
    let key = SecretKey::from_seed([16; 32]);
    let now = chrono::Utc::now().timestamp();
    let member = Application {
        home: broker.admission_home().unwrap(),
        member_key: key.public_key(),
        handle: "github:pending".to_owned(),
        audience: broker.audience(),
        id: "10".repeat(16),
        issued: now,
        expires: now + DAY,
    }
    .sign(&key)
    .unwrap();
    let start = Instant::now();
    let confirm = member.body.reference();
    let reply = broker
        .decide_application(&member, &confirm, Choice::Approve)
        .unwrap();
    for _ in 0..20 {
        assert_eq!(
            broker
                .decide_application(&member, &confirm, Choice::Approve)
                .unwrap(),
            reply
        );
    }
    let decisions = start.elapsed();
    let start = Instant::now();
    let mut docs = vec![];
    for i in 60..92 {
        docs.push(
            broker
                .propose_introduction(
                    LOCAL.into(),
                    partner(i, SecretKey::from_seed([i; 32]).public_key()),
                )
                .unwrap(),
        );
    }
    let created = start.elapsed();
    let start = Instant::now();
    for doc in docs.iter().cycle().take(100) {
        assert_eq!(&broker.introduction(&doc.invitation.body.id).unwrap(), doc);
    }
    eprintln!(
        "21 decisions {decisions:?}, 32 proposals {created:?}, 100 reads {:?}",
        start.elapsed()
    );
    assert_eq!(open(), 10_000);
}
