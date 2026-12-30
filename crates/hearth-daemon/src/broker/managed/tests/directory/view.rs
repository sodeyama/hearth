mod load;
use super::*;

#[test]
fn a_stop_or_a_clock_reversal_requires_another_owner_challenge() {
    let d = Display::new();
    let mut old = d.note(200);
    assert!(d.put(&old, 201).unwrap());
    let page = query(&d.audience.viewer, None);
    let detail = query(&d.audience.viewer, Some(old.generation.clone()));
    assert_eq!(d.read(&page, 300).unwrap().page.rows.len(), 1);
    let pending = d.note(301);
    let b = &d.lab.broker;
    b.transact(|db| {
        db.execute("UPDATE owner_devices SET stop_revision=1", [])?;
        Ok(())
    })
    .unwrap();
    assert!(d.read(&detail, 302).unwrap().page.rows.is_empty());
    assert!(d.challenge(&d.audience, 303).is_err());
    b.transact(|db| {
        db.execute("UPDATE owner_devices SET closed_through=1", [])?;
        Ok(())
    })
    .unwrap();
    assert!(d.read(&page, 304).unwrap().page.rows.is_empty());
    assert!(d.put(&pending, 305).is_err());
    old.sequence += 1;
    assert!(d.put(&old, 306).is_err());
    let mut new = d.note(310);
    assert!(d.put(&new, 311).unwrap());
    assert_eq!(
        d.read(&page, 315).unwrap().page.rows[0].slot,
        new.generation
    );
    assert!(d.read(&detail, 316).unwrap().page.rows.is_empty());
    assert!(d.read(&page, 314).is_err());
    assert!(d.read(&page, 320).unwrap().page.rows.is_empty());
    new.sequence += 1;
    assert!(d.put(&new, 321).is_err());
    new.disclosure = None;
    new.revision += 1;
    assert!(d.put(&new, 322).unwrap());
}

#[test]
fn a_full_challenge_set_replaces_its_own_pending_slot_without_changing_visibility() {
    let d = Display::new();
    let entry = d.note(200);
    assert!(d.put(&entry, 204).unwrap());
    let to = |i| {
        let mut a = d.audience.clone();
        a.viewer.member = format!("github:item{i}@home.example");
        a
    };
    for n in 0..32 {
        d.challenge(&to(n), 205).unwrap();
    }
    assert!(d.challenge(&to(32), 206).is_err());
    d.challenge(&to(0), 207).unwrap();
    let page = query(&d.audience.viewer, None);
    assert_eq!(d.read(&page, 208).unwrap().page.rows.len(), 1);
    let mut retired = entry;
    retired.disclosure = None;
    retired.revision += 1;
    retired.sequence += 1;
    assert!(d.put(&retired, 209).unwrap());
    assert!(d.read(&page, 210).unwrap().page.rows.is_empty());
}
use hearth_client::capacity::{Browse, Reply, Selection};

fn query(account: &Account, reference: Option<String>) -> Browse {
    Browse {
        issuer: account.guild.clone(),
        audience: Audience {
            viewer: account.clone(),
            agreement: None,
        },
        request: id(222),
        observed_ms: BASE + 300,
        selection: reference.map_or(Selection::Page { after: None }, |slot| Selection::Exact {
            slot,
        }),
    }
}

impl Display {
    fn read(&self, q: &Browse, ms: i64) -> Result<Reply> {
        let b = &self.lab.broker;
        let mut q = q.clone();
        q.observed_ms = BASE + ms;
        let a = b.transact(|db| b.local_capacity(db, &q.audience.viewer, &q, &self.at(ms)?))?;
        assert!(a.answers(&q, BASE + ms));
        Ok(a)
    }
}

#[test]
fn both_list_and_detail_hide_an_unlisted_device_even_from_an_enrolled_owner() {
    let d = Display::new();
    let user = &d.audience.viewer;
    let n = d.note(200);
    let page = query(user, None);
    let exact = query(user, Some(n.generation.clone()));
    assert!(d.read(&page, 300).unwrap().page.rows.is_empty());
    assert!(d.read(&exact, 300).unwrap().page.rows.is_empty());
    assert!(d.put(&n, 301).unwrap());
    let listing = d.read(&page, 302).unwrap();
    assert_eq!(listing.page, d.read(&exact, 303).unwrap().page);
    assert_eq!(listing.page.rows.len(), 1);
    assert!(listing.page.rows[0].disclosure.free);
    let output = serde_json::to_string(&listing).unwrap();
    let h = &d.host;
    for private in [
        &h.device.target.id,
        &h.device.pairing,
        &h.device.execution,
        &h.instance,
        &h.pool,
        &h.enforcer,
    ] {
        assert!(!output.contains(private));
    }
    for q in [
        query(&d.lab.owner, None),
        query(&d.lab.owner, Some(n.generation.clone())),
    ] {
        assert!(d.read(&q, 304).unwrap().page.rows.is_empty());
    }
    let mut busy = n.clone();
    busy.sequence += 1;
    busy.observed_ms += 15000;
    busy.expires_ms += 15000;
    busy.disclosure.as_mut().unwrap().free = false;
    assert!(d.put(&busy, 15300).unwrap());
    let rows = d.read(&page, 15301).unwrap().page.rows;
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].disclosure.free);
    assert_eq!(rows[0].expires_ms, BASE + 45000);
    let mut end = busy.clone();
    end.sequence += 1;
    end.revision += 1;
    end.disclosure = None;
    assert!(d.put(&end, 15303).unwrap());
    assert!(d.put(&busy, 15304).is_err());
    for q in [&page, &exact] {
        assert!(d.read(q, 15305).unwrap().page.rows.is_empty());
    }
}

#[test]
fn expiring_a_listing_does_not_release_or_reassign_a_held_shard() {
    let mut d = Display::new();
    let other = Lab::new();
    let (plan, p) = dispatch::pool(&other, 1, 4);
    d.host = p[0].host.clone();
    d.audience.viewer = other.owner.clone();
    d.lab = other;
    let b = &d.lab.broker;
    b.enqueue_at(&plan, || BASE + 165).unwrap();
    let n = d.note(200);
    assert!(d.put(&n, 201).unwrap());
    let q = query(&d.lab.owner, None);
    assert_eq!(d.read(&q, 300).unwrap().page.rows.len(), 1);
    let req = dispatch::request(&p[0], 1, 1);
    let assigned = b.poll_at(&req, || BASE + 301).unwrap();
    assert!(assigned.award.is_some());
    assert!(d.read(&q, 45000).unwrap().page.rows.is_empty());
    assert!(
        d.read(&query(&d.lab.owner, Some(n.generation)), 45001)
            .unwrap()
            .page
            .rows
            .is_empty()
    );
    b.transact(|db| {
        assert_eq!(store::active_leases_of(db, &d.lab.owner.member)?, 1);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_full_poll_budget_or_a_clock_reversal_cannot_leak_the_last_answer() {
    let mut d = Display::new();
    let n = d.note(200);
    assert!(d.put(&n, 201).unwrap());
    let q = query(&d.audience.viewer, None);
    for i in 0..120 {
        assert_eq!(d.read(&q, 300 + i).unwrap().page.rows.len(), 1);
    }
    assert!(d.read(&q, 420).is_err());
    assert!(
        d.read(&query(&d.lab.owner, None), 421)
            .unwrap()
            .page
            .rows
            .is_empty()
    );
    assert!(d.read(&q, 60299).is_err());
    assert!(d.read(&q, 60300).unwrap().page.rows.is_empty());
    d.restart();
    assert!(d.read(&query(&d.lab.owner, None), 100).is_err());
    assert!(d.read(&q, 60301).unwrap().page.rows.is_empty());
}

#[test]
fn a_device_heartbeat_cannot_extend_or_restore_an_owners_advertisement() {
    let d = Display::new();
    let mut n = d.note(15000);
    assert!(d.put(&n, 15001).unwrap());
    let q = query(&d.audience.viewer, None);
    let exact = query(&d.audience.viewer, Some(n.generation.clone()));
    let heartbeat = |s| {
        d.lab
            .broker
            .transact(|db| {
                db.execute("UPDATE owner_devices SET last_seen_s=?1", [BASE / 1000 + s])?;
                Ok(())
            })
            .unwrap()
    };
    let initial = d.read(&q, 15002).unwrap();
    assert_eq!(initial.page.rows[0].expires_ms, BASE + 45000);
    heartbeat(25_i64);
    assert_eq!(
        d.read(&exact, 25001).unwrap().page.rows[0].expires_ms,
        BASE + 45000
    );
    assert!(d.read(&q, 45000).unwrap().page.rows.is_empty());
    heartbeat(46);
    assert!(d.read(&q, 46000).unwrap().page.rows.is_empty());
    assert!(d.read(&exact, 46001).unwrap().page.rows.is_empty());
    n.observed_ms = BASE + 46002;
    n.expires_ms = n.observed_ms + 45000;
    n.sequence += 1;
    assert!(d.put(&n, 46003).is_err());
    let mut next = d.note(46100);
    assert!(d.put(&next, 46101).unwrap());
    assert_ne!(next.generation, n.generation);
    assert_eq!(
        d.read(&q, 46102).unwrap().page.rows[0].expires_ms,
        BASE + 91000
    );
    heartbeat(60);
    next.sequence += 1;
    next.observed_ms = BASE + 61100;
    next.expires_ms = next.observed_ms + 45000;
    assert!(d.put(&next, 61101).unwrap());
    assert_eq!(
        d.read(&q, 92000).unwrap().page.rows[0].expires_ms,
        BASE + 105000
    );
}

#[tokio::test]
async fn a_previous_start_and_a_late_refresh_cannot_reopen_a_withdrawn_view() {
    use hearth_client::managed::Ending;
    let lab = Lab::new();
    let (plan, policies) = dispatch::pool(&lab, 2, 16);
    let viewer = Account {
        guild: lab.owner.guild.clone(),
        member: "github:bob@home.example".into(),
        key: key(200).public_key(),
    };
    lab.broker
        .add_member(
            Identity::new("github:bob", "home.example", viewer.key.clone()),
            instant(BASE),
        )
        .unwrap();
    let d = Display {
        lab,
        host: policies[0].host.clone(),
        start: Instant::now(),
        audience: Audience {
            viewer: viewer.clone(),
            agreement: None,
        },
    };
    let b = &d.lab.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let mut n = d.note(175);
    assert!(d.put(&n, 176).unwrap());
    let list = query(&viewer, None);
    let one = query(&viewer, Some(n.generation.clone()));
    let r = dispatch::request(&policies[0], 1, 1);
    let granted = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, output) = receipt::valid(&plan, &policies[0], &r, &granted);
    let start = proof.start();
    assert!(b.start_at(&start, || BASE + 240).unwrap());
    assert_eq!(d.read(&list, 241).unwrap().page.rows.len(), 1);
    let mut delayed = n.clone();
    delayed.sequence += 1;
    delayed.observed_ms = BASE + 242;
    n.disclosure = None;
    n.sequence = u32::MAX;
    n.revision += 1;
    n.observed_ms = BASE + 243;
    assert!(d.put(&n, 243).unwrap());
    let (evidence, give_back) = retire::interrupted(&granted, 1, Ending::Interrupted);
    assert!(
        b.reconcile_at(&evidence, Some(&give_back), || BASE + 245)
            .unwrap()
    );
    let next = dispatch::request(&policies[1], 2, 1);
    let retry = b.poll_at(&next, || BASE + 250).unwrap();
    assert_eq!(retry.award.as_ref().unwrap().grant.body.attempt, 2);
    assert!(!b.start_at(&start, || BASE + 260).unwrap());
    assert!(d.put(&delayed, 270).is_err());
    assert!(b.accept_at(&proof, &output, || BASE + 301).await.is_err());
    assert!(d.read(&list, 302).unwrap().page.rows.is_empty());
    assert!(d.read(&one, 303).unwrap().page.rows.is_empty());
    assert_eq!(b.poll_at(&next, || BASE + 320).unwrap(), retry);
}
