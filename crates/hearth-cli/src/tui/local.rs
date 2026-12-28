use chrono::Utc;
use hearth_cli::setup::{
    error::{Fault, Result},
    operation,
    schema::Role,
    store::{self, Store},
    supervisor,
};
use serde_json::Value;

pub struct Local {
    name: String,
    revision: u32,
    controller: Option<Value>,
    worker: Option<Value>,
    pub only: bool,
}

impl Local {
    pub fn read(name: &str, only: bool) -> Result<Self> {
        let db = Store::open(&store::home()?, false)?;
        let (revision, profile) = operation::current(&db, name)?;
        let now = Utc::now().timestamp();
        let lookup = |role: Role| -> Result<Option<Value>> {
            if !profile.roles.contains(&role) {
                return Ok(None);
            }
            let status = supervisor::status(&db.conn, name, role, now)?;
            if status["revision"] != revision {
                return Err(Fault::Conflict);
            }
            Ok(Some(status))
        };
        let controller = lookup(Role::Controller)?;
        let worker = lookup(Role::Worker)?;
        if controller.is_none() && worker.is_none() {
            return Err(Fault::Unavailable);
        }
        Ok(Self {
            name: name.into(),
            revision,
            controller,
            worker,
            only,
        })
    }

    pub fn stopping(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|r| r["stop_requested"] == true && r["running"] != false)
    }

    pub fn panel(&self, out: &mut Vec<String>) {
        out.push(format!(
            "04  Local services   /   {}   /   saved revision {}",
            self.name, self.revision
        ));
        out.push(String::new());
        out.push("Service       Process       Revision     Last report      Login".into());
        let now = Utc::now().timestamp();
        for (label, entry) in [
            ("Controller", self.controller.as_ref()),
            ("Worker", self.worker.as_ref()),
        ] {
            let Some(row) = entry else { continue };
            let age = row["observed"]
                .as_i64()
                .and_then(|t| now.checked_sub(t))
                .filter(|t| *t >= 0);
            let phase = if row["running"] != false
                && row["observed"].is_number()
                && age.is_none_or(|a| a > supervisor::LIVE)
            {
                "stale"
            } else {
                row["phase"].as_str().unwrap_or("unknown")
            };
            let age = age.map_or_else(|| "--".into(), |v| format!("{v}s ago"));
            let revision = row["observed_revision"]
                .as_u64()
                .map_or_else(|| "--".into(), |v| format!("r{v}"));
            let reg = &row["registration"];
            let login = if reg["login_needs_review"] == true {
                "review"
            } else if reg["login_registered"] == true {
                "configured"
            } else {
                "off"
            };
            out.push(format!(
                "{label:<14}{phase:<14}{revision:<13}{age:<17}{login}"
            ));
            if let Some(id) = row["instance"].as_str() {
                let state = if row["stop_requested"] == true && row["running"] != false {
                    "   stop requested, unconfirmed"
                } else if row["restart_required"] == true {
                    "   restart required"
                } else {
                    ""
                };
                out.push(format!("  instance {id}{state}"));
            }
        }
        out.push(String::new());
        if self.worker.is_some() {
            out.push("Managed intake OFF   /   Worker supervision cannot accept jobs.".into());
        }
        out.push("Stale = unconfirmed. Separately launched workers are outside this view.".into());
        if self.only {
            out.push("Local view only. No connection to the Guild.".into())
        }
    }
}
