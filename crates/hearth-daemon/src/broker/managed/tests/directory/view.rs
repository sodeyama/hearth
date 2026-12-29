use super::*;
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
