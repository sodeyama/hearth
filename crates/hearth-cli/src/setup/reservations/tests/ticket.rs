use super::*;
use hearth_client::{
    device::Target as PairTarget,
    introduction::Guild,
    managed::{Account, Device, Host, PoolHold},
};
use hearth_core::SecretKey;

pub(super) fn key(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}
pub(super) fn host() -> Host {
    Host {
        owner: Account {
            guild: Guild {
                domain: "home.example".into(),
                key: key(1).public_key(),
            },
            member: "github:alice@home.example".into(),
            key: key(2).public_key(),
        },
        device: Device {
            target: PairTarget {
                id: hex::encode([4; 16]),
                generation: 1,
            },
            pairing: hex::encode([5; 32]),
            execution: key(3).public_key(),
        },
        enforcer: key(21).public_key(),
        pool: hex::encode([22; 32]),
        instance: hex::encode([6; 16]),
    }
}

pub(super) fn booking(h: &Host) -> Reservation {
    Reservation {
        pool: Pool {
            physical: [22; 32],
            enforcer: hex::decode(&h.enforcer[8..]).unwrap().try_into().unwrap(),
            ..POOL
        },
        holder: Holder::from_host(h).unwrap(),
        ..TICKET
    }
}

#[test]
fn the_private_ticket_commits_to_the_physical_authority_and_device_instance() {
    let pin = host();
    let expected = booking(&pin);
    assert_eq!(
        hex::encode(expected.holder.owner),
        "e849ef6eede15d1b11be73eb85bb13a96c081cbe734757007d9e6334a0622c8f"
    );
    assert_eq!(
        expected.commitment(),
        "2fd329816fe40cd5f70f3ca8e0edaa46ab2702006a73fdd1c6c0b2067d2bcfee"
    );
    let dedicated = Reservation {
        pool: Pool {
            access: Access::Dedicated,
            ..expected.pool
        },
        ..expected
    };
    assert_eq!(
        dedicated.commitment(),
        "16576cb4ef45877a9891b7e7476b553ffc15319a3e6bdb4a903cfe5763d2ad8b"
    );
    let hold = PoolHold {
        host: pin,
        offer: hex::encode([51; 32]),
        reservation: expected.commitment(),
        epoch: expected.epoch,
        memory_gib: 4,
        issued: expected.begins_ms,
        expires: expected.ends_ms,
    };
    assert!(expected.matches(&hold));
    for wrong in [
        dedicated,
        Reservation {
            ticket: [19; 16],
            ..expected
        },
        Reservation {
            epoch: 5,
            ..expected
        },
        Reservation {
            ends_ms: expected.ends_ms + 1,
            ..expected
        },
        Reservation {
            holder: OWNER,
            ..expected
        },
    ] {
        assert!(!wrong.matches(&hold));
    }
    let mut changed = hold.clone();
    changed.host.enforcer = key(24).public_key();
    assert!(!expected.matches(&changed));
    changed = hold.clone();
    changed.host.instance = hex::encode([55; 16]);
    assert!(!expected.matches(&changed));
    changed = hold.clone();
    changed.issued -= 1;
    assert!(!expected.matches(&changed));
    changed = hold;
    changed.expires += 1;
    assert!(!expected.matches(&changed));
}
