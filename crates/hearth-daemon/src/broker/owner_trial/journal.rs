use super::registry::{Lab, START};
use crate::Broker;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Time {
    pub wall: i64,
    pub elapsed: i64,
}
pub fn time(seconds: i64) -> Time {
    Time {
        wall: START.checked_add(seconds).unwrap(),
        elapsed: seconds,
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Journal {
    #[serde(skip)]
    pub changes: Vec<super::timeline::Change>,
    pub serial: u64,
    pub now: Time,
    pub online: bool,
    pub fence: u64,
    pub intents: std::collections::BTreeMap<String, super::intent::Intent>,
    pub keys: super::pins::History,
    pub block_results: u64,
    pub gates: std::collections::BTreeMap<String, super::events::Gate>,
    pub results: std::collections::BTreeMap<String, super::acceptance::Outcome>,
    pub claims: std::collections::BTreeMap<String, super::claim::Claim>,
    pub issues: std::collections::BTreeMap<String, super::allocation::Issue>,
    pub reservations: std::collections::BTreeMap<String, super::reservation::Hold>,
    pub orders: std::collections::BTreeMap<String, super::order::Plan>,
    pub offers: std::collections::BTreeMap<String, super::consent::Enrollment>,
}

impl Journal {
    pub fn load(db: &Connection) -> Self {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS trial_event(
           serial INTEGER PRIMARY KEY, wall INTEGER NOT NULL, elapsed INTEGER NOT NULL,
           action TEXT NOT NULL, snapshot TEXT NOT NULL) STRICT;",
        )
        .unwrap();
        let raw: Option<String> = db
            .query_row(
                "SELECT snapshot FROM trial_event ORDER BY serial DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .unwrap();
        let mut state = raw
            .map(|s| serde_json::from_str(&s).unwrap())
            .unwrap_or_else(|| Self {
                changes: Vec::new(),
                serial: 0,
                now: time(0),
                online: true,
                fence: 0,
                intents: Default::default(),
                keys: Default::default(),
                block_results: 0,
                gates: Default::default(),
                results: Default::default(),
                claims: Default::default(),
                issues: Default::default(),
                reservations: Default::default(),
                orders: Default::default(),
                offers: Default::default(),
            });
        state.changes = super::timeline::read(db);
        state
    }

    pub fn save(&self, db: &Connection, event: &str) {
        db.execute(
            "INSERT INTO trial_event VALUES(?1,?2,?3,?4,?5)",
            params![
                i64::try_from(self.serial).unwrap(),
                self.now.wall,
                self.now.elapsed,
                event,
                serde_json::to_string(self).unwrap()
            ],
        )
        .unwrap();
    }

    pub fn advance(&mut self, at: Time) -> bool {
        self.serial = self.serial.checked_add(1).unwrap();
        if at.wall < self.now.wall
            || at.elapsed < self.now.elapsed
            || at.wall.checked_sub(START) != Some(at.elapsed)
        {
            self.online = false;
            self.fence = self.serial;
            self.block_results = self.serial;
            return false;
        }
        self.now = at;
        true
    }
}

impl Lab {
    pub fn snapshot(&self) -> Journal {
        self.transact(Journal::load)
    }

    pub fn step<T>(
        &self,
        at: Time,
        action: &str,
        op: impl FnOnce(&mut Journal, &Connection) -> Option<T>,
    ) -> Option<T> {
        self.transact(|db| {
            let mut journal = Journal::load(db);
            journal
                .keys
                .remember(db, self, journal.serial.checked_add(1).unwrap());
            let answer = if journal.advance(at) && journal.online {
                op(&mut journal, db)
            } else {
                None
            };
            journal.save(db, action);
            answer
        })
    }

    pub fn decision<T>(
        &self,
        at: Time,
        action: &str,
        op: impl FnOnce(&mut Journal, &Connection) -> Option<T>,
    ) -> Option<T> {
        self.transact(|db| {
            let mut j = Journal::load(db);
            j.advance(at);
            let reply = op(&mut j, db);
            j.save(db, action);
            reply
        })
    }
    pub fn interrupt(&self, at: Time) {
        self.step(at, "interrupt", |j, _| {
            j.fence = j.serial;
            j.online = false;
            Some(())
        });
    }

    pub fn reconcile(&self, at: Time) -> bool {
        self.transact(|db| {
            let mut state = Journal::load(db);
            let recovered = state.advance(at);
            if recovered && !state.online {
                state.online = true;
                state.fence = state.serial;
            }
            state.save(db, "reconcile");
            recovered
        })
    }

    pub fn restart(&mut self, at: Time) {
        self.interrupt(at);
        self.broker = Broker::open(self.broker.config().clone())
            .unwrap()
            .with_device_control()
            .unwrap();
    }
}

#[test]
fn same_second_decisions_have_a_durable_order_and_two_clock_gate() {
    let mut home = Lab::new();
    let inspect = |home: &Lab, t| home.step(t, "observe", |s, _| Some(s.serial));
    assert_eq!(inspect(&home, time(1)), Some(1));
    assert_eq!(inspect(&home, time(1)), Some(2));
    home.restart(time(1));
    assert_eq!(home.snapshot().fence, 3);
    assert_eq!(inspect(&home, time(1)), None);
    assert!(home.reconcile(time(1)));
    assert_eq!(inspect(&home, time(1)), Some(6));
    assert_eq!(inspect(&home, time(0)), None);
    assert!(!home.reconcile(time(0)));
    assert_eq!(inspect(&home, time(2)), None);
    assert!(home.reconcile(time(3)));
    assert_eq!(
        inspect(
            &home,
            Time {
                wall: START + 3,
                elapsed: 5
            }
        ),
        None
    );
    assert!(!home.snapshot().online);
}
