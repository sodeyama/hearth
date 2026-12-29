use super::*;
use crate::managed::Account;
use hearth_core::SecretKey;

#[test]
fn a_full_page_is_private_to_one_member_query_and_keeps_the_first_expiry() {
    let key = |i| SecretKey::from_seed([i; 32]);
    let domain = [
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61),
    ]
    .join(".");
    let issuer = Guild {
        domain: domain.clone(),
        key: key(1).public_key(),
    };
    let viewer = Account {
        guild: Guild {
            domain: "viewer.example".into(),
            key: key(2).public_key(),
        },
        member: "github:reader@viewer.example".into(),
        key: key(3).public_key(),
    };
    let q = Browse {
        issuer: issuer.clone(),
        audience: Audience {
            viewer,
            agreement: Some("a".repeat(64)),
        },
        selection: Selection::Page { after: None },
        request: "0".repeat(32),
        observed_ms: 10_001,
    };
    let forwarded = q.clone().sign(&key(2)).unwrap();
    assert!(forwarded.forwarded(10_002));
    assert!(!q.clone().sign(&key(3)).unwrap().forwarded(10_002));
    let owner = Account {
        guild: issuer.clone(),
        member: format!("github:{}@{domain}", "a".repeat(249)),
        key: key(4).public_key(),
    };
    let rows = (1..=PAGE_SIZE)
        .map(|i| Entry {
            owner: owner.clone(),
            slot: format!("{i:032x}"),
            revision: u32::MAX,
            sequence: u32::MAX,
            observed_ms: 10_000,
            expires_ms: 55_000,
            disclosure: Disclosure {
                label: "a".repeat(32),
                runtime: format!("hearth/mlx-lm@sha256:{}", "f".repeat(64)),
                memory_gib: Some(u32::MAX),
                free: false,
            },
        })
        .collect::<Vec<_>>();
    let next = Some(rows.last().unwrap().slot.clone());
    let mut page = Page { rows, next };
    let seal = page.seal(&q, 10_002).unwrap().sign(&key(1)).unwrap();
    let response = Reply {
        page: page.clone(),
        seal,
    };
    assert!(serde_json::to_vec(&response).unwrap().len() < 256 * 1024);
    assert!(response.answers(&q, 54_999));
    assert!(!response.answers(&q, 55_000));
    assert!(!response.answers(&q, 10_001));
    let mut other = response.clone();
    other.page.rows[0].disclosure.free = true;
    assert!(!other.answers(&q, 10_003));
    let mut other = response.clone();
    other.page.next = None;
    assert!(!other.answers(&q, 10_003));
    for i in 0..5 {
        let mut changed = q.clone();
        match i {
            0 => changed.request = "1".repeat(32),
            1 => changed.audience.viewer.key = key(5).public_key(),
            2 => {
                changed.selection = Selection::Page {
                    after: page.next.clone(),
                }
            }
            3 => changed.audience.agreement = Some("f".repeat(64)),
            _ => {
                changed.selection = Selection::Exact {
                    slot: page.rows[0].slot.clone(),
                }
            }
        }
        assert!(!response.answers(&changed, 10_003));
    }
    page.rows.swap(0, 1);
    assert!(page.seal(&q, 10_002).is_none());
    page.rows.swap(0, 1);
    let mut extra = page.rows[0].clone();
    extra.slot = "f".repeat(32);
    page.rows.push(extra);
    assert!(page.seal(&q, 10_002).is_none());
    page.rows.truncate(1);
    let exact = Browse {
        selection: Selection::Exact {
            slot: page.rows[0].slot.clone(),
        },
        ..q
    };
    assert!(page.seal(&exact, 10_002).is_none());
    page.next = None;
    assert!(page.seal(&exact, 10_002).is_some());
    page.rows[0].slot = "d".repeat(32);
    assert!(page.seal(&exact, 10_002).is_none());
    page.rows.clear();
    assert!(page.seal(&exact, 10_002).is_some());
}
