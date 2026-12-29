use super::screen::{Rig, install};
use super::*;
use hearth_client::scoped::{Inspect, Lookup};
use std::time::Instant;

#[test]
#[ignore = "performance measurement with signed requests"]
fn ten_thousand_shards_of_scoped_work_keep_one_visible_page_and_one_choice() {
    let home = Lab::new();
    let writer = participant(&home, 41);
    let pin = install(&home, &writer, 41, 1);
    let b = &home.broker;
    let mut s = plan(&home, std::slice::from_ref(&writer), 1);
    s.manifest = s
        .manifest
        .replace("dataset_items = 16", "dataset_items = 40000");
    let actor = &home.owner;
    let author = Credentials::new("github:alice", &actor.guild.domain, key(2));
    let draft = ScopeDraft::preview(&s.manifest, actor).unwrap();
    assert_eq!(draft.quote.shards, 10000);
    let review = draft.review.reference();
    s.approval = ScopeApproval::approve(&s.manifest, &author, &actor.guild.key, &review).unwrap();
    s.stage.body.review = review;
    s.stage.body.issued = Utc::now().timestamp_millis();
    s.stage = s.stage.body.sign(&key(2)).unwrap();
    let start = Instant::now();
    assert!(b.stage_scoped(actor, &s).unwrap());
    let stage = start.elapsed();
    let list = Inspect {
        requester: actor.clone(),
        target: Lookup::List {
            after: String::new(),
        },
        request: id(123),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(2))
    .unwrap();
    let start = Instant::now();
    let page = b.scoped_read(actor, &list).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert!(page.file.is_none() && page.next.is_none());
    let read = start.elapsed();
    let r = Rig::new(&home, &home, None, &s, &pin, 41, 1);
    let on = || r.local();
    let x = r.offer(&on);
    let start = Instant::now();
    let bid = b.reserve_scoped(b, &x).unwrap();
    let selected = b.choose_scoped(b, &x, &bid).unwrap().unwrap();
    let choose = start.elapsed();
    let start = Instant::now();
    for _ in 0..100 {
        let reply = b.choose_scoped(b, &x, &bid).unwrap().unwrap();
        assert_eq!(selected, reply);
    }
    let elapsed = start.elapsed();
    let (bids, count): (u32, u32) = b
        .transact(|db| {
            Ok(db.query_row(
                "SELECT (SELECT COUNT(*) FROM scoped_bids),(SELECT COUNT(*) FROM scoped_choices)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!((bids, count), (1, 1));
    eprintln!(
        "10000 scoped shards: stage {stage:?}, page {read:?}, bid and choice {choose:?}, 100 retries {elapsed:?}"
    );
}
