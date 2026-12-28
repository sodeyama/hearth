use super::{consent::Enrollment, journal::Journal};
use hearth_client::device::{FRESH, Target};
use rusqlite::Connection;

pub fn install(db: &Connection) {
    db.execute_batch("
        CREATE TABLE trial_controls(
            seq INTEGER PRIMARY KEY, after_event INTEGER NOT NULL, at_s INTEGER NOT NULL,
            owner TEXT NOT NULL,id TEXT NOT NULL,generation INTEGER NOT NULL, fingerprint TEXT NOT NULL,
            registered INTEGER NOT NULL, seen INTEGER, revoked INTEGER, previous INTEGER NOT NULL,
            revision INTEGER NOT NULL,closed INTEGER NOT NULL
        ) STRICT;
        CREATE TRIGGER trial_registration AFTER INSERT ON owner_devices BEGIN
            INSERT INTO trial_controls VALUES(NULL,(SELECT COALESCE(MAX(serial),0) FROM trial_event),
                NEW.registered_s,NEW.owner,NEW.id,NEW.generation,NEW.fingerprint,
                NEW.registered_s,NEW.last_seen_s,NEW.revoked_s,0,NEW.stop_revision,NEW.closed_through);
        END;
        CREATE TRIGGER trial_fence AFTER UPDATE ON owner_devices BEGIN
            INSERT INTO trial_controls VALUES(NULL,(SELECT COALESCE(MAX(serial),0) FROM trial_event),
                CASE WHEN NEW.revoked_s IS NOT NULL THEN NEW.revoked_s
                     WHEN NEW.stop_revision!=OLD.stop_revision THEN
                         (SELECT requested_s FROM owner_stops WHERE owner=NEW.owner AND revision=NEW.stop_revision)
                     ELSE NEW.last_seen_s END,
                NEW.owner,NEW.id,NEW.generation,NEW.fingerprint,
                NEW.registered_s,NEW.last_seen_s,NEW.revoked_s,OLD.stop_revision,NEW.stop_revision,NEW.closed_through);
        END;").unwrap();
}

#[derive(Debug)]
pub struct Change {
    pub after: u64,
    pub changed: i64,
    owner: String,
    target: Target,
    fingerprint: String,
    registered: i64,
    seen: Option<i64>,
    revoked: Option<i64>,
    pub previous: u32,
    pub revision: u32,
    closed: u32,
}

pub fn read(db: &Connection) -> Vec<Change> {
    let mut query=db.prepare("SELECT after_event,at_s,owner,id,generation,fingerprint,registered,seen,revoked,previous,revision,closed
        FROM trial_controls ORDER BY seq").unwrap();
    query
        .query_map([], |r| {
            Ok(Change {
                after: u64::try_from(r.get::<_, i64>(0)?).unwrap(),
                changed: r.get(1)?,
                owner: r.get(2)?,
                target: Target {
                    id: r.get(3)?,
                    generation: r.get(4)?,
                },
                fingerprint: r.get(5)?,
                registered: r.get(6)?,
                seen: r.get(7)?,
                revoked: r.get(8)?,
                previous: r.get(9)?,
                revision: r.get(10)?,
                closed: r.get(11)?,
            })
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

impl Journal {
    pub fn witnessed(&self, row: &Enrollment, serial: u64, at: i64) -> bool {
        let o = &row.proof.body;
        self.changes
            .iter()
            .rev()
            .find(|c| c.after < serial && c.target == o.target)
            .is_some_and(|c| {
                c.owner == o.authority.owner
                    && c.changed <= at
                    && c.registered == row.witness.enrolled
                    && c.fingerprint == o.fingerprint
                    && c.revoked.is_none()
                    && c.previous <= c.revision
                    && c.revision == o.stop
                    && c.closed == c.revision
                    && c.seen
                        .is_some_and(|s| (0..FRESH).contains(&at.saturating_sub(s)))
            })
    }
}

#[test]
fn same_second_remote_stop_and_arrival_keep_their_commit_order() {
    use super::{
        allocation::Request,
        journal::time,
        outbox::Outbox,
        registry::{Lab, START},
        reservation::Token,
        wire::id,
        worker::Worker,
    };
    use hearth_client::device::{Command, Scope};
    for stop_first in [false, true] {
        let lab = Lab::new();
        let mut w = Worker::enroll(&lab, 1, 1, 1, START);
        let t = time(0);
        let offer = lab.consent(&mut w, 1, 1, t);
        let job = lab.order(1, &[&offer], t);
        lab.submit(&job, t).unwrap();
        let slot = Token::new(1, &offer, 1, t, time(60));
        assert!(lab.reserve(&slot, t));
        let grant = lab.allocate(&Request::new(&slot, &job, 1), t).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let spool = Outbox::open(&dir.path().join("pending.db"));
        spool.run(&w, &lab, &grant, t).unwrap();
        let stop = || {
            lab.control(
                Command::Stop {
                    scope: Scope::All,
                    request_id: id(90),
                },
                START,
            )
        };
        if stop_first {
            stop();
        }
        let ack = spool.send(&w, &lab, &slot.lease, t);
        assert_eq!(ack.is_none(), stop_first);
        if !stop_first {
            stop();
        }
        let state = lab.snapshot();
        let event = state
            .changes
            .iter()
            .find(|e| e.previous < e.revision)
            .unwrap();
        assert_eq!(event.changed, START);
        assert_eq!(event.after < state.serial, stop_first);
        assert_eq!(spool.send(&w, &lab, &slot.lease, t), ack);
        let view = state.inspect(&lab.pin, &job.body.job).unwrap();
        assert_eq!(view.provisional.len(), usize::from(!stop_first));
    }
}
