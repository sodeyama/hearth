use super::*;
use hearth_client::capacity::{PAGE_BYTES, PAGE_SIZE};

fn sample(n: u8, role: u8) -> SecretKey {
    let mut seed = [n; 32];
    seed[31] = role;
    seed[30] = 254;
    SecretKey::from_seed(seed)
}

fn participant(d: &Display) -> Account {
    let mut user = d.lab.owner.clone();
    let identity = Identity::new("github:second", "home.example", key(205).public_key());
    user.key = identity.public_key.clone();
    user.member = identity.canonical_id();
    d.lab.broker.add_member(identity, instant(BASE)).unwrap();
    user
}

fn advertise(d: &Display, owner: &Account, member: &SecretKey, n: u8) -> String {
    let lab = &d.lab;
    let b = &lab.broker;
    let (host, reg) = lab.install_for(
        n,
        owner,
        member,
        &sample(n, 0),
        &sample(n, 1),
        &sample(n, 2),
    );
    b.enroll_execution_at(&host, &reg, || BASE + 5).unwrap();
    b.transact(|db| {
        db.execute(
            "UPDATE owner_devices SET last_seen_s=?1 WHERE id=?2",
            params![BASE / 1000, host.device.target.id],
        )?;
        let stamp = d.at(300)?;
        let c = b.local_challenge(db, owner, &host.device.target, &d.audience, &stamp)?;
        let ad = Notice {
            host,
            audience: c.audience,
            generation: c.generation.clone(),
            revision: c.revision,
            sequence: 1,
            observed_ms: stamp.now,
            expires_ms: stamp.now + 45000,
            disclosure: Some(Disclosure {
                label: format!("Mac {n}"),
                runtime: crate::MlxRuntime::reference(),
                memory_gib: Some(8),
                free: true,
            }),
        }
        .sign(member)
        .unwrap();
        assert!(b.local_update(db, &ad, &stamp)?);
        Ok(c.generation)
    })
    .unwrap()
}

#[test]
#[ignore = "creates two private device inventories and measures signed pages"]
fn full_directory_pages_apply_visibility_before_the_cursor() {
    let d = Display::new();
    let other = participant(&d);
    let mut rows = Vec::new();
    for n in 2..=105 {
        let slot = if n <= 53 {
            advertise(&d, &d.lab.owner, &key(2), n)
        } else {
            advertise(&d, &other, &key(205), n)
        };
        rows.push((slot, n));
    }
    rows.sort_unstable();
    let (hidden, n) = rows.remove(8);
    let b = &d.lab.broker;
    b.transact(|db| {
        store::devices::revoke(
            db,
            if n <= 53 {
                &d.lab.owner.member
            } else {
                &other.member
            },
            &Target {
                id: id(n),
                generation: 1,
            },
            BASE / 1000,
        )?;
        Ok(())
    })
    .unwrap();
    let viewer = &d.audience.viewer;
    let q = query(viewer, None);
    let start = Instant::now();
    let full = d.read(&q, 310).unwrap();
    let bytes = serde_json::to_vec(&full).unwrap().len();
    eprintln!(
        "signed directory page: {:?}, {bytes} bytes",
        start.elapsed()
    );
    assert!(bytes <= PAGE_BYTES);
    assert_eq!(full.page.rows.len(), PAGE_SIZE);
    assert_eq!(full.page.next.as_ref(), Some(&rows[PAGE_SIZE - 1].0));
    let mut tail = q;
    tail.selection = Selection::Page {
        after: full.page.next,
    };
    let rest = d.read(&tail, 311).unwrap();
    assert_eq!(rest.page.rows.len(), 3);
    assert!(rest.page.next.is_none());
    let actual: Vec<_> = full
        .page
        .rows
        .into_iter()
        .chain(rest.page.rows)
        .map(|r| r.slot)
        .collect();
    assert_eq!(actual, rows.into_iter().map(|(s, _)| s).collect::<Vec<_>>());
    assert!(
        d.read(&query(viewer, Some(hidden)), 312)
            .unwrap()
            .page
            .rows
            .is_empty()
    );
    assert!(
        d.read(&query(&other, None), 313)
            .unwrap()
            .page
            .rows
            .is_empty()
    );
}

#[test]
#[ignore = "fills one execution key's distinct viewer history"]
fn full_directory_audiences_preserve_refresh_and_retirement() {
    let d = Display::new();
    let mut n = d.note(200);
    assert!(d.put(&n, 201).unwrap());
    for i in 1..=256 {
        let mut to = d.audience.clone();
        to.viewer.member = format!("github:item{i}@home.example");
        let c = d.challenge(&to, 210).unwrap();
        let mut current = n.clone();
        current.audience = to;
        current.observed_ms = c.issued_ms;
        current.generation = c.generation;
        let result = d.put(&current, 210);
        if i < 256 {
            assert!(result.unwrap());
        } else {
            assert!(result.is_err());
        }
    }
    n.sequence += 1;
    n.disclosure.as_mut().unwrap().free = false;
    assert!(d.put(&n, 300).unwrap());
    let q = query(&d.audience.viewer, None);
    assert!(!d.read(&q, 310).unwrap().page.rows[0].disclosure.free);
    n.sequence += 1;
    n.revision += 1;
    n.disclosure = None;
    assert!(d.put(&n, 320).unwrap());
    assert!(d.read(&q, 330).unwrap().page.rows.is_empty());
    let replacement = d.note(340);
    assert!(d.put(&replacement, 350).unwrap());
}
