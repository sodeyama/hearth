use super::*;
use hearth_client::scoped::{Inspect, Lookup};

fn query(who: &Account, n: u8, target: Lookup) -> Signed<Inspect> {
    Inspect {
        requester: who.clone(),
        target,
        request: id(88),
        issued: BASE + 200,
    }
    .sign(&key(n))
    .unwrap()
}

#[test]
fn only_a_requester_can_inspect_their_staged_file_and_a_closed_job_stays_closed() {
    let lab = Lab::new();
    let w = participant(&lab, 31);
    let x = participant(&lab, 32);
    let b = &lab.broker;
    let author = &lab.owner;
    let s = plan(&lab, std::slice::from_ref(&w), 8);
    b.stage_at(author, &s, || BASE + 120).unwrap();
    let show = Lookup::Show {
        job: s.approval.review.body.job.clone(),
    };
    let q = query(author, 2, show.clone());
    let read = |who, ask: &Signed<Inspect>| b.scoped_read_at(who, ask, || BASE + 220).unwrap();
    let data = read(author, &q);
    assert_eq!(data.rows.len(), 1);
    assert_eq!(data.file, Some(s.clone()));
    assert!(!data.rows[0].closed);
    for (who, n) in [(&w, 31), (&x, 32)] {
        let missing = read(who, &query(who, n, Lookup::Show { job: id(200) }));
        assert!(missing.rows.is_empty() && missing.next.is_none() && missing.file.is_none());
        assert_eq!(read(who, &query(who, n, show.clone())), missing);
        assert_eq!(
            read(
                who,
                &query(
                    who,
                    n,
                    Lookup::List {
                        after: String::new()
                    }
                )
            ),
            missing
        );
        assert!(b.scoped_read_at(who, &q, || BASE + 230).is_err());
    }
    b.close_scoped_at(author, &close(&s, 300), || BASE + 301)
        .unwrap();
    assert!(b.scoped_read_at(author, &q, || BASE + 302).unwrap().rows[0].closed);
    assert!(b.scoped_read_at(author, &q, || BASE + 60200).is_err());
    b.transact(|db| {
        db.execute("UPDATE scoped_jobs SET manifest=manifest||' '", [])?;
        Ok(())
    })
    .unwrap();
    assert!(b.scoped_read_at(author, &q, || BASE + 320).is_err());
    assert!(read(&x, &query(&x, 32, show)).rows.is_empty());
}

#[test]
fn pagination_filters_on_the_full_owner_and_never_includes_a_manifest() {
    let lab = Lab::new();
    let who = &lab.owner;
    let w = participant(&lab, 31);
    let b = &lab.broker;
    let mut ids = Vec::new();
    for n in 1..=65 {
        let file = plan(&lab, std::slice::from_ref(&w), n);
        b.stage_at(who, &file, || BASE + 110).unwrap();
        ids.push(file.approval.review.body.job);
    }
    ids.sort();
    for (actor, k, count) in [(who, 2, 64), (&w, 31, 0)] {
        let q = query(
            actor,
            k,
            Lookup::List {
                after: String::new(),
            },
        );
        let p = b.scoped_read_at(actor, &q, || BASE + 300).unwrap();
        assert_eq!(p.rows.len(), count);
        assert!(p.file.is_none());
        if count == 0 {
            assert!(p.next.is_none());
            continue;
        }
        assert_eq!(p.next.as_ref(), Some(&ids[63]));
        let remainder = query(
            actor,
            k,
            Lookup::List {
                after: p.next.unwrap(),
            },
        );
        let last = b.scoped_read_at(actor, &remainder, || BASE + 320).unwrap();
        assert_eq!(last.rows.len(), 1);
        assert!(last.next.is_none() && last.file.is_none());
        assert_eq!(
            p.rows
                .into_iter()
                .chain(last.rows)
                .map(|r| r.job)
                .collect::<Vec<_>>(),
            ids
        );
    }
}
