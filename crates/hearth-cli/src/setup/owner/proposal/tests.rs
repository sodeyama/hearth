use super::*;
use hearth_client::auth::manifest_payload;
use hearth_client::device::Target;
use hearth_client::introduction::Guild;
use hearth_client::managed::{Account, Device};
use hearth_core::SecretKey;

pub(super) const TEMPLATE: &str =
    include_str!("../../../../../hearth-client/src/managed/tests/gpu.toml");

fn key(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}

pub(super) fn owner(dir: &Path) -> (Route, String, Vec<String>) {
    let creds = Credentials::new("github:alice", "home.example", key(2));
    let identity = dir.join("member");
    creds.create(&identity).unwrap();
    let route = Route {
        name: "console".into(),
        installation: store::id().unwrap(),
        revision: 2,
        url: "http://127.0.0.1:9876".into(),
        identity,
        owner: creds.identity,
        pin: key(1).public_key(),
    };
    let devices: Vec<_> = (3..=4u8)
        .map(|i| Device {
            target: Target {
                id: hex::encode([i; 16]),
                generation: 1,
            },
            pairing: hex::encode([i + 10; 32]),
            execution: key(i).public_key(),
        })
        .collect();
    let ids = devices.iter().map(|d| d.target.id.clone()).collect();
    let inv = Inventory {
        version: 1,
        owner: Account {
            guild: Guild {
                domain: route.owner.guild_domain.clone(),
                key: route.pin.clone(),
            },
            member: route.owner.canonical_id(),
            key: route.owner.public_key.clone(),
        },
        observed_at_ms: 1000,
        devices,
        salt: store::id().unwrap(),
    };
    (route, store::encode(&inv).unwrap(), ids)
}

#[test]
fn local_review_is_bound_to_exact_inputs_and_context_but_cannot_sign_a_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path();
    let (route, inventory, mut ids) = owner(inbox);
    ids.reverse();
    let (proposal, preview) =
        Proposal::prepare(&route, inbox, TEMPLATE.into(), inventory, ids, 11).unwrap();
    assert_eq!(preview.selected.len(), 2);
    let raw = TEMPLATE.replace("@owner_devices@", &preview.device_scope);
    assert!(
        verify_signature(
            &route.owner.public_key,
            &manifest_payload("home.example", &raw),
            &proposal.seal
        )
        .is_err()
    );
    let id = proposal.id();
    assert_ne!(id, proposal.template_id());
    let verify = |p: &Proposal| p.inspect(&route, inbox, id);
    let copy: Proposal = store::decode(&store::encode(&proposal).unwrap()).unwrap();
    assert_eq!(verify(&copy).unwrap().job, preview.job);
    assert!(!proposal.pending_at(10));
    assert!(proposal.pending_at(11));
    assert!(proposal.pending_at(910));
    assert!(!proposal.pending_at(911));
    assert!(
        proposal
            .inspect(&route, inbox, proposal.template_id())
            .is_err()
    );
    let other = tempfile::tempdir().unwrap();
    assert!(proposal.inspect(&route, other.path(), id).is_err());
    for change in 0..7 {
        let mut p = proposal.clone();
        match change {
            0 => p.body.template.push('\n'),
            1 => p.body.inventory.push(' '),
            2 => {
                p.body.selected.pop();
            }
            3 => p.body.template_id = store::id().unwrap(),
            4 => {
                p.body.prepared += 1;
                p.body.expires += 1;
            }
            5 => p.body.selected.reverse(),
            _ => p.body.draft_id = store::id().unwrap(),
        }
        assert!(verify(&p).is_err());
    }
    for change in 0..5 {
        let mut r = route.clone();
        match change {
            0 => r.name.push('2'),
            1 => r.pin = key(8).public_key(),
            2 => r.url.push('/'),
            3 => r.revision += 1,
            _ => r.installation = store::id().unwrap(),
        }
        assert!(proposal.inspect(&r, inbox, id).is_err());
    }
}

#[test]
fn neither_unselected_devices_nor_a_different_home_can_be_sealed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut r, inventory, ids) = owner(dir.path());
    let prepare = |route: &Route, chosen, now| {
        Proposal::prepare(
            route,
            dir.path(),
            TEMPLATE.into(),
            inventory.clone(),
            chosen,
            now,
        )
    };
    assert!(prepare(&r, vec![], 1).is_err());
    assert!(prepare(&r, vec![ids[0].clone(); 2], 1).is_err());
    assert!(prepare(&r, ids.clone(), 0).is_err());
    assert!(prepare(&r, ids.clone(), i64::MAX).is_err());
    assert!(prepare(&r, ids.clone(), 1).is_ok());
    r.pin = key(9).public_key();
    assert!(prepare(&r, ids, 1).is_err());
}
