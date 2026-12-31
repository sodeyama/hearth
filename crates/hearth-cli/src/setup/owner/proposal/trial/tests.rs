use super::super::tests::{TEMPLATE, owner};
use super::*;
use hearth_client::{
    auth::manifest_payload,
    managed::{Device, Offer, Order, OrderRuntime, Role},
};
use hearth_core::SecretKey;

fn key(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}
fn plan(inv: Inventory, preview: &Preview, at: i64) -> OwnerPlan {
    let manifest = TEMPLATE.replace("@owner_devices@", &preview.device_scope);
    let signature = key(2).sign(&manifest_payload("home.example", &manifest));
    let device: Device = preview.selected[0].clone();
    let offer = Offer {
        owner: inv.owner.clone(),
        device,
        instance: store::id().unwrap(),
        local_barrier: 0,
        stop_revision: 0,
        consent_revision: 1,
        policy: "b0".repeat(32),
        id: store::id().unwrap(),
        issued: at,
        expires: at + 600_000,
    }
    .sign(&key(3))
    .unwrap();
    let order = Order {
        provider: inv.owner.clone(),
        requester: inv.owner,
        job: preview.job.clone(),
        manifest: preview.manifest_sha256.clone(),
        role: Role::Generate,
        runtime: OrderRuntime::Isolated {
            isolated: vec![preview.workload.runtimes[0].clone()],
        },
        limit: 1,
        generation: 1,
        id: store::id().unwrap(),
        issued: at,
        expires: at + 500_000,
        offers: vec![offer.body.reference()],
    }
    .sign(&key(2))
    .unwrap();
    OwnerPlan {
        manifest,
        signature,
        salt: inv.salt,
        order,
        offers: vec![offer],
    }
}

#[test]
fn a_signed_intent_consumes_one_sealed_review_before_any_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let dbpath = root.join("store");
    let mut db = Store::open(&dbpath, true).unwrap();
    let (mut route, inv, ids) = owner(root);
    route.installation = db.installation.clone();
    use crate::setup::{schema::Role as ProfileRole, settings::Profile};
    use serde_json::json;
    let profile = Profile {
        roles: [ProfileRole::Console].into(),
        settings: [
            ("console.broker".into(), json!(route.url)),
            ("console.broker_key".into(), json!(route.pin)),
            ("console.identity".into(), json!(route.identity)),
        ]
        .into(),
    };
    db.conn
        .execute(
            "INSERT INTO revisions VALUES(?1,?2,?3)",
            params![route.name, route.revision, store::encode(&profile).unwrap()],
        )
        .unwrap();
    let at = chrono::Utc::now().timestamp_millis() - 1000;
    let data: Inventory = store::decode(&inv).unwrap();
    let (proposal, preview) = Proposal::prepare(
        &route,
        root,
        TEMPLATE.into(),
        inv,
        vec![ids[0].clone()],
        at / 1000,
    )
    .unwrap();
    let id = proposal.id();
    db.conn.execute_batch(registry::TABLE).unwrap();
    db.conn
        .execute(
            "INSERT INTO managed_proposals VALUES(?1,?2,?3,?4,?5,?6,0)",
            params![
                data.salt,
                id,
                proposal.template_id(),
                proposal.prepared(),
                proposal.expires(),
                proposal.seal
            ],
        )
        .unwrap();
    let original = root.join(format!("managed-{id}.json"));
    let plan = plan(data, &preview, at);
    let intent = Intent::prepare(
        &plan,
        proposal.review(&route).unwrap(),
        store::id().unwrap(),
        at,
    )
    .unwrap();
    let expected = intent.reference();
    let support = [1, 3].map(|n| Support::attest(&intent, &plan, &key(n), at).unwrap());
    let commit = |db: &mut Store, confirmation: &str| {
        Approval {
            proposal: &proposal,
            route: &route,
            inbox: root,
            plan: plan.clone(),
            intent: intent.clone(),
            support: support.to_vec(),
            confirmation,
        }
        .commit_in(db)
    };
    assert!(commit(&mut db, &expected).is_err());
    private::create(&original, &proposal).unwrap();
    assert!(commit(&mut db, id).is_err());
    let change = |db: &mut Store, settings: &str| {
        assert_eq!(
            db.conn
                .execute(
                    "UPDATE revisions SET body=?1 WHERE name=?2 AND revision=?3",
                    params![settings, route.name, route.revision]
                )
                .unwrap(),
            1
        );
    };
    change(&mut db, "{}");
    assert!(commit(&mut db, &expected).is_err());
    let alternate = root.join("another");
    Credentials::new("github:alice", "home.example", key(2))
        .create(&alternate)
        .unwrap();
    for (field, value) in [
        ("console.broker", json!("http://127.0.0.1:9877")),
        ("console.broker_key", json!(key(9).public_key())),
        ("console.identity", json!(alternate)),
    ] {
        let mut other = profile.clone();
        other.settings.insert(field.into(), value);
        other.validate().unwrap();
        change(&mut db, &store::encode(&other).unwrap());
        assert!(commit(&mut db, &expected).is_err());
    }
    change(&mut db, &store::encode(&profile).unwrap());
    db.conn.execute_batch(TABLE).unwrap();
    db.conn.execute_batch("CREATE TEMP TRIGGER skip BEFORE INSERT ON trial_sends BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert!(commit(&mut db, &expected).is_err());
    db.conn.execute_batch("DROP TRIGGER skip").unwrap();
    let doc = commit(&mut db, &expected).unwrap();
    assert_eq!(doc.intent(), &intent);
    assert!(commit(&mut db, &expected).is_err());
    drop(db);
    let mut reopened = Store::open(&dbpath, false).unwrap();
    assert!(commit(&mut reopened, &expected).is_err());
    let tx = reopened.conn.transaction().unwrap();
    assert_eq!(
        proposal.retained(&tx, &route, at / 1000).unwrap(),
        ReviewState::TrialRecorded
    );
    assert_eq!(
        tx.query_row("SELECT bytes FROM trial_sends", [], |row| row
            .get::<_, Vec<u8>>(0))
            .unwrap(),
        doc.verified_bytes().unwrap()
    );
    tx.commit().unwrap();
    use hearth_client::managed::trial::{Answer, Receipt};
    let tracked = Tracked {
        draft: id,
        route: &route,
    };
    assert!(tracked.receipt(&mut reopened).unwrap().is_none());
    let first = tracked.lookup(&mut reopened).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let missing = Answer {
        inquiry: first.body.reference(),
        receipt: None,
        issued: now,
    }
    .sign(&key(1))
    .unwrap();
    assert!(
        tracked
            .resolve(&mut reopened, &first, &missing)
            .unwrap()
            .is_none()
    );
    assert!(commit(&mut reopened, &expected).is_err());
    let q = tracked.lookup(&mut reopened).unwrap();
    let at = chrono::Utc::now().timestamp_millis();
    let receipt = Receipt {
        request: intent.request.clone(),
        admission: doc.digest().unwrap(),
        job: preview.job.clone(),
        admitted: true,
        recorded_ms: at,
    }
    .sign(&key(1))
    .unwrap();
    let wrong = Receipt {
        admitted: false,
        ..receipt.body.clone()
    }
    .sign(&key(1))
    .unwrap();
    let answer = Answer {
        inquiry: q.body.reference(),
        receipt: Some(receipt.clone()),
        issued: at,
    }
    .sign(&key(1))
    .unwrap();
    assert!(tracked.resolve(&mut reopened, &first, &answer).is_err());
    assert!(tracked.receipt(&mut reopened).unwrap().is_none());
    assert_eq!(
        tracked.resolve(&mut reopened, &q, &answer).unwrap(),
        Some(receipt.clone())
    );
    assert_eq!(
        tracked.resolve(&mut reopened, &first, &missing).unwrap(),
        Some(receipt.clone())
    );
    assert!(tracked.remember(&mut reopened, &receipt).is_ok());
    assert!(tracked.remember(&mut reopened, &wrong).is_err());
    drop(reopened);
    let mut again = Store::open(&dbpath, false).unwrap();
    assert_eq!(tracked.receipt(&mut again).unwrap(), Some(receipt));
    assert!(tracked.lookup(&mut again).is_err());
    let tx = again.conn.transaction().unwrap();
    assert_eq!(
        proposal.retained(&tx, &route, at / 1000).unwrap(),
        ReviewState::TrialAdmitted
    );
    tx.commit().unwrap();
    assert!(commit(&mut again, &expected).is_err());
}
