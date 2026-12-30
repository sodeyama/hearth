use super::*;
use crate::capacity::{Audience, Disclosure, Notice};

#[test]
fn sign_private_scope_separately_from_the_disclosed_content() {
    let notice = Notice {
        host: Host {
            owner: owner(),
            device: offer(1).device,
            enforcer: key(20).public_key(),
            pool: hash(1),
            instance: token(1),
        },
        audience: Audience {
            viewer: Account {
                member: "github:bob@home.example".into(),
                key: key(11).public_key(),
                ..owner()
            },
            agreement: None,
        },
        generation: token(10),
        revision: 1,
        sequence: 1,
        observed_ms: START,
        expires_ms: START + 45000,
        disclosure: Some(Disclosure {
            label: "夜のMac 1".into(),
            runtime: format!("hearth/mlx-lm@sha256:{}", hash(8)),
            memory_gib: Some(8),
            free: true,
        }),
    };
    let sign = |n: Notice| n.sign(&key(2)).unwrap();
    let doc = sign(notice.clone());
    assert!(doc.current(START));
    assert!(doc.current(START + 44999));
    assert!(!doc.current(START - 1));
    assert!(!doc.current(START + 45000));
    let mut busy = notice.clone();
    busy.disclosure.as_mut().unwrap().free = false;
    assert!(sign(busy.clone()).current(START));
    assert!(
        busy.disclosure
            .as_ref()
            .unwrap()
            .same_permission(notice.disclosure.as_ref().unwrap())
    );
    let mut withdrawn = notice.clone();
    withdrawn.disclosure = None;
    assert!(sign(withdrawn).current(START));

    for i in 0..17 {
        let mut copy = doc.clone();
        let n = &mut copy.body;
        let d = n.disclosure.as_mut().unwrap();
        match i {
            0 => n.generation = token(11),
            1 => n.host.device.target.generation += 1,
            2 => n.audience.viewer.key = key(12).public_key(),
            3 => n.host.pool = hash(9),
            4 => n.disclosure = None,
            5 => n.observed_ms -= 1,
            6 => n.expires_ms += 1,
            7 => n.revision = 0,
            8 => n.sequence = 0,
            9 => n.audience.agreement = Some(hash(2)),
            10 => d.free = false,
            11 => d.label = "a".repeat(33),
            12 => d.runtime = "latest".into(),
            13 => d.memory_gib = Some(0),
            14 => d.label = "\x1b[1m".into(),
            15 => d.memory_gib = None,
            _ => d.label = "192.168.1.1".into(),
        }
        assert!(!copy.current(START));
        if matches!(i,5..=9|11..=14|16) {
            assert!(!sign(copy.body).current(START));
        }
    }
}
