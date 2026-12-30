use super::{Fault, Result, Route, store};
use hearth_client::device::{Device, Response, Scope, Target};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const SQL: &str = "
CREATE TABLE IF NOT EXISTS console_stops(
 authority TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL,
 pending INTEGER NOT NULL, checked INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(authority,id)) STRICT;
CREATE INDEX IF NOT EXISTS pending_console_stops ON console_stops(authority,pending,checked);
";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frozen {
    target: Target,
    fingerprint: String,
    acknowledged: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    pub request_id: String,
    scope: Scope,
    created: i64,
    revision: Option<u32>,
    targets: Vec<Frozen>,
    refused: bool,
    #[serde(default)]
    conflict: bool,
    #[serde(default)]
    archived: bool,
}

impl Stop {
    fn new(id: &str, scope: &Scope, at: i64) -> Self {
        Self {
            request_id: id.into(),
            scope: scope.clone(),
            created: at,
            revision: None,
            targets: vec![],
            refused: false,
            archived: false,
            conflict: false,
        }
    }

    pub fn acknowledged(&self) -> Option<(usize, usize)> {
        self.revision.map(|_| {
            (
                self.targets.iter().filter(|d| d.acknowledged).count(),
                self.targets.len(),
            )
        })
    }

    pub fn pending(&self) -> bool {
        !self.archived && !self.refused && self.acknowledged().is_none_or(|(n, total)| n < total)
    }

    pub fn counts(&self) -> Option<hearth_client::managed::Counts> {
        let (closed, total) = self.acknowledged()?;
        hearth_client::managed::Counts::control_only(closed, total)
    }

    pub fn state(&self) -> &'static str {
        match (self.refused, self.acknowledged()) {
            (true, _) => "refused",
            (_, None) => "delivery_unconfirmed",
            (_, Some((ack, total))) if ack == total => "intake_closed",
            _ => "awaiting_confirmation",
        }
    }

    pub fn summary(&self) -> Value {
        json!({"request_id":self.request_id,"created":self.created,"scope":self.scope,
            "revision":self.revision,"state":self.state(),"archived":self.archived,"targets":self.targets,
            "acknowledged":self.acknowledged().map(|(n,_)|n),
            "pending":self.acknowledged().map(|(n,all)|all-n),"source":"saved",
            "stop_counts":self.counts(),"process_termination_verified":false})
    }

    fn accept(&mut self, rev: u32, rows: &[Device]) -> Result<()> {
        if rev == 0
            || rows.is_empty()
            || self.revision.is_some_and(|old| old != rev)
            || self.revision.is_some() && rows.len() != self.targets.len()
            || matches!(&self.scope,Scope::One{target} if rows.len()!=1||rows[0].target!=*target)
        {
            return Err(Fault::InvalidResponse);
        }
        let mut next = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let old = self.targets.get(i);
            if old.is_some_and(|d| d.target != row.target || d.fingerprint != row.fingerprint) {
                return Err(Fault::InvalidResponse);
            }
            next.push(Frozen {
                target: row.target.clone(),
                fingerprint: row.fingerprint.clone(),
                acknowledged: row.closed_through >= rev || old.is_some_and(|d| d.acknowledged),
            });
        }
        self.revision = Some(rev);
        self.targets = next;
        self.archived = false;
        self.refused = false;
        Ok(())
    }
}

fn load(db: &Connection, account: &str, id: &str) -> Result<Option<Stop>> {
    let raw = db
        .query_row(
            "SELECT body FROM console_stops WHERE authority=?1 AND id=?2",
            params![account, id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    raw.map(|s| {
        let stop: Stop = store::decode(&s)?;
        if stop.request_id != id {
            return Err(Fault::InvalidResponse);
        }
        Ok(stop)
    })
    .transpose()
}

impl Route {
    pub(super) fn authority(&self) -> Result<String> {
        store::encode(&(
            &self.name,
            &self.installation,
            &self.owner,
            &self.url,
            &self.pin,
        ))
    }

    pub fn saved(&self, id: &str) -> Result<Option<Stop>> {
        let s = store::Store::open(&store::home()?, false)?;
        s.conn.busy_timeout(std::time::Duration::ZERO)?;
        if self.installation != s.installation
            || store::load(&s.conn, &self.name, None)?.0 != self.revision
        {
            return Err(Fault::Conflict);
        }
        load(&s.conn, &self.authority()?, id)
    }

    pub(super) fn transaction<T>(
        &self,
        work: impl FnOnce(&Connection, &str) -> Result<T>,
    ) -> Result<T> {
        let mut s = store::Store::open(&store::home()?, false)?;
        if self.installation != s.installation {
            return Err(Fault::Conflict);
        }
        let account = self.authority()?;
        let tx = s
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if store::load(&tx, &self.name, None)?.0 != self.revision {
            return Err(Fault::Conflict);
        }
        tx.execute_batch(SQL)?;
        let result = work(&tx, &account)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn remember(&self, id: &str, scope: &Scope) -> Result<bool> {
        if !hearth_core::names::is_lower_hex(id, 32)
            || matches!(scope,Scope::One{target} if !target.valid())
        {
            return Err(Fault::Input("request_id"));
        }
        self.transaction(|db, account| {
            if let Some(previous) = load(db, account, id)? {
                if &previous.scope != scope {
                    return Err(Fault::Conflict);
                }
                return Ok(false);
            }
            let stop = Stop::new(id, scope, chrono::Utc::now().timestamp());
            db.execute(
                "INSERT INTO console_stops(authority,id,body,pending) VALUES(?1,?2,?3,1)",
                params![account, id, store::encode(&stop)?],
            )?;
            Ok(true)
        })
    }

    pub fn recent(&self, id: Option<&str>) -> Result<Vec<Stop>> {
        self.transaction(|db, account| {
            if let Some(id) = id {
                return Ok(vec![load(db, account, id)?.ok_or(Fault::Unavailable)?]);
            }
            let mut q = db.prepare(
                "SELECT body FROM console_stops WHERE authority=?1 ORDER BY rowid DESC LIMIT 12",
            )?;
            let rows = q.query_map([account], |r| r.get::<_, String>(0))?;
            rows.map(|row| store::decode(&row?)).collect()
        })
    }

    pub fn archive_unknown(&self, id: &str) -> Result<Stop> {
        self.transaction(|db, account| {
            let mut stop = load(db, account, id)?.ok_or(Fault::Unavailable)?;
            if stop.refused || stop.revision.is_some() {
                return Err(Fault::Conflict);
            }
            stop.archived = true;
            db.execute(
                "UPDATE console_stops SET pending=0,body=?3 WHERE authority=?1 AND id=?2",
                params![account, id, store::encode(&stop)?],
            )?;
            Ok(stop)
        })
    }

    pub fn pending_stop(&self) -> Result<Option<Stop>> {
        self.transaction(|db, account| {
            let id = db
                .query_row(
                    "SELECT id FROM console_stops WHERE authority=?1 AND pending=1
                ORDER BY checked,rowid LIMIT 1",
                    [account],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            if let Some(id) = id {
                load(db, account, &id)
            } else {
                Ok(None)
            }
        })
    }

    pub(super) fn refused(&self, id: &str) -> Result<Option<Fault>> {
        self.transaction(|db, account| {
            Ok(load(db, account, id)?.filter(|s| s.refused).map(|s| {
                if s.conflict {
                    Fault::Conflict
                } else {
                    Fault::Unavailable
                }
            }))
        })
    }

    pub(super) fn note(
        &self,
        id: &str,
        reply: Option<&Response>,
        refused: Option<Fault>,
    ) -> Result<Option<Stop>> {
        self.transaction(|db,account|{
            let Some(mut stop)=load(db,account,id)?else{return Ok(None)};
            if let Some(data)=reply{
                let Response::Stop{request_id,scope,revision,targets}=data else{return Err(Fault::InvalidResponse)};
                if request_id!=id{return Err(Fault::InvalidResponse)}
                if stop.refused||scope!=&stop.scope{return Err(Fault::Conflict)}
                stop.accept(*revision,targets)?;
            }else if let Some(reason)=refused&&stop.revision.is_none(){
                stop.refused=true;
                stop.conflict=reason==Fault::Conflict;
            }
            db.execute("UPDATE console_stops SET body=?3,pending=?4,checked=1+
                   (SELECT COALESCE(MAX(checked),0) FROM console_stops WHERE authority=?1 AND pending=1)
                   WHERE authority=?1 AND id=?2",params![account,id,store::encode(&stop)?,stop.pending()])?;
            Ok(Some(stop))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_evidence_cannot_regress_or_be_credited_to_a_replacement() {
        let target = Target {
            id: "a".repeat(32),
            generation: 1,
        };
        let mut receipt = Stop::new(
            &"b".repeat(32),
            &Scope::One {
                target: target.clone(),
            },
            120,
        );
        let mut row = Device {
            target,
            fingerprint: "c".repeat(64),
            registered_at: 100,
            revoked_at: None,
            last_seen: Some(116),
            stop_revision: 2,
            closed_through: 1,
        };
        assert!(receipt.pending());
        let mut observe = |d: &Device| receipt.accept(2, std::slice::from_ref(d));
        row.target.generation = 2;
        assert!(observe(&row).is_err());
        row.target.generation = 1;
        observe(&row).unwrap();
        assert_eq!(receipt.acknowledged(), Some((0, 1)));
        row.closed_through = 2;
        receipt.accept(2, std::slice::from_ref(&row)).unwrap();
        row.closed_through = 1;
        receipt.accept(2, std::slice::from_ref(&row)).unwrap();
        assert!(!receipt.pending());
        assert!(receipt.accept(1, std::slice::from_ref(&row)).is_err());
        row.fingerprint = "f".repeat(64);
        assert!(receipt.accept(2, &[row]).is_err());
        assert_eq!(receipt.acknowledged(), Some((1, 1)));
        assert_eq!(receipt.summary()["stop_counts"]["intake_closed"], 1);
        assert_eq!(receipt.summary()["stop_counts"]["execution_confirmed"], 0);
        assert_eq!(receipt.summary()["stop_counts"]["exit_unconfirmed"], 1);
    }
}
