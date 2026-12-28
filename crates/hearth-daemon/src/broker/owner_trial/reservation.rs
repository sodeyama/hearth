use super::{
    consent::{Enrollment, Slot},
    journal::Time,
    registry::Lab,
    wire::{Grant, Offer, Record, Signed, id},
};
use hearth_client::device::Target;
use hearth_core::names::is_lower_hex;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Token {
    pub id: String,
    pub lease: String,
    pub offer: String,
    pub target: Target,
    pub instance: String,
    pub slot: Slot,
    pub issued: i64,
    pub expires: i64,
}

impl Token {
    pub fn new(seed: u32, offer: &Signed<Offer>, pool: u32, start: Time, end: Time) -> Self {
        Self {
            id: id(1000 + seed),
            lease: id(seed),
            offer: offer.body.reference(),
            target: offer.body.target.clone(),
            instance: offer.body.instance.clone(),
            slot: Slot { pool, slot: 0 },
            issued: start.wall,
            expires: end.wall,
        }
    }

    fn matches(&self, entry: &Enrollment) -> bool {
        let body = &entry.proof.body;
        self.slot == entry.slot
            && self.target == body.target
            && self.instance == body.instance
            && self.offer == body.reference()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hold {
    pub token: Token,
    pub acquired: u64,
    pub held_until: i64,
    pub lost: Option<u64>,
    pub released: Option<u64>,
}

impl Hold {
    pub fn covers(&self, offer: &Enrollment, g: &Grant, serial: u64) -> bool {
        let t = &self.token;
        self.acquired < serial
            && self.lost.is_none_or(|n| n > serial)
            && self.released.is_none_or(|n| n > serial)
            && t.matches(offer)
            && g.reservation == t.id
            && g.lease == t.lease
            && g.offer == t.offer
            && t.issued <= g.issued
            && t.expires >= g.expires
    }
}

impl Lab {
    pub fn reserve(&self, token: &Token, at: Time) -> bool {
        if !is_lower_hex(&token.id, 32)
            || !is_lower_hex(&token.lease, 32)
            || token.issued != at.wall
            || token
                .expires
                .checked_sub(at.wall)
                .is_none_or(|seconds| seconds < 2)
        {
            return false;
        }
        self.step(at, "reserve", |j, db| {
            if let Some(existing) = j.reservations.get(&token.id) {
                return (existing.token == *token
                    && existing.lost.is_none()
                    && existing.released.is_none())
                .then_some(());
            }
            let entry = j.current(db, self, &token.offer)?;
            if !token.matches(entry)
                || j.reservations.values().any(|h| {
                    h.token.lease == token.lease
                        || (h.token.slot == token.slot
                            && h.released.is_none()
                            && h.held_until > at.wall)
                })
            {
                return None;
            }
            j.reservations.insert(
                token.id.clone(),
                Hold {
                    token: token.clone(),
                    acquired: j.serial,
                    held_until: token.expires,
                    lost: None,
                    released: None,
                },
            );
            Some(())
        })
        .is_some()
    }
    pub fn lose(&self, id: &str, at: Time) -> Option<()> {
        self.step(at, "lost", |j, _| {
            let hold = j.reservations.get_mut(id)?;
            hold.lost.get_or_insert(j.serial);
            Some(())
        })
    }
}

#[test]
fn two_installations_cannot_double_book_the_same_physical_slot() {
    use super::{journal::time, registry::START, worker::Worker};
    let lab = Lab::new();
    let mut a = Worker::enroll(&lab, 1, 1, 1, START);
    let mut b = Worker::enroll(&lab, 2, 1, 2, START);
    let now = time(0);
    let first = lab.consent(&mut a, 1, 1, now);
    let second = lab.consent(&mut b, 2, 1, now);
    let mut token = Token::new(4, &first, 1, now, time(1));
    assert!(!lab.reserve(&token, now));
    token.expires = time(4).wall;
    assert!(lab.reserve(&token, now));
    assert!(lab.reserve(&token, now));
    let mut other = Token::new(5, &second, 1, now, time(5));
    assert!(!lab.reserve(&other, now));
    let grant = Grant {
        order: "a".repeat(64),
        lease: token.lease.clone(),
        offer: token.offer.clone(),
        reservation: token.id.clone(),
        shard: 0,
        attempt: 1,
        issued: now.wall,
        expires: time(4).wall,
    };
    let covers = || {
        let state = lab.snapshot();
        state.reservations[&token.id].covers(&state.offers[&token.offer], &grant, state.serial + 1)
    };
    assert!(covers());
    lab.lose(&token.id, now).unwrap();
    assert!(!covers());
    assert!(!lab.reserve(&token, now));
    assert!(!lab.reserve(&other, now));
    other = Token::new(6, &second, 1, time(4), time(10));
    assert!(lab.reserve(&other, time(4)));
}
