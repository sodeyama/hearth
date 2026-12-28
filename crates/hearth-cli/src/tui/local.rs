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
    installation: String,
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
            installation: db.installation,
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
        if let Some(worker) = &self.worker {
            let slot = &worker["slot"];
            let lock = if slot["emergency_locked"] == true {
                "EMERGENCY LOCK"
            } else {
                "No emergency lock"
            };
            let check = match slot["last_check"].as_str() {
                Some("running" | "queued") if worker["running"] != true => "unconfirmed",
                Some(value) => value,
                None => "none",
            };
            out.push(format!(
                "Managed intake OFF   /   {lock}   /   Last check {check}"
            ));
        }
        out.push("Stale = unconfirmed. Separately launched workers are outside this view.".into());
        if self.only {
            out.push("Local view only. No connection to the Guild.".into())
        }
    }
}

impl Local {
    pub fn target(&self) -> Option<&str> {
        let status = self.worker.as_ref()?;
        if status["stop_requested"] == true || status["running"] == false {
            return None;
        }
        status["instance"]
            .as_str()
            .filter(|id| hearth_core::names::is_lower_hex(id, 32))
    }
    fn stop(&self, id: &str) -> Result<()> {
        if self.target() != Some(id) {
            return Err(Fault::Conflict);
        }
        let mut db = Store::open(&store::home()?, false)?;
        if self.installation != db.installation {
            return Err(Fault::Conflict);
        }
        supervisor::emergency_stop(&mut db, &self.name, id, Utc::now().timestamp())?;
        Ok(())
    }
}

#[derive(Default)]
pub struct Confirmation {
    target: Option<String>,
    message: Option<&'static str>,
}
impl Confirmation {
    pub fn recheck(&mut self, current: Option<&Local>) {
        if self.target.is_some() && current.and_then(Local::target) != self.target.as_deref() {
            self.target = None;
            self.message = Some("Worker changed. Stop cancelled.");
        } else if current.is_none() || current.is_some_and(|l| l.target().is_none()) {
            self.message = None;
        }
    }
    pub fn engaged(&self) -> bool {
        self.target.is_some() || self.message.is_some()
    }
    pub fn footer(&self, current: &Local) -> String {
        if let Some(id) = &self.target {
            return format!(
                "Stop local worker {} and lock?   Y confirm   Esc cancel   q quit",
                &id[..8]
            );
        }
        if let Some(info) = self.message {
            return format!("{info}   Esc back   q quit");
        }
        if current.target().is_some() {
            return "! stop worker supervisor and lock   H home   ? keys   q quit".into();
        }
        "4 services   H home   ? keys   q quit".into()
    }
    pub fn key(&mut self, key: crossterm::event::KeyCode, current: &Local) -> bool {
        use crossterm::event::KeyCode::Char;
        self.message = None;
        if let Some(id) = self.target.take() {
            if key == Char('Y') {
                self.message = Some(if current.stop(&id).is_ok() {
                    "Stop requested. Waiting for confirmation."
                } else {
                    "Could not request stop. Check service status."
                });
            }
            return true;
        }
        if key == Char('!') {
            self.target = current.target().map(str::to_owned);
            return true;
        }
        false
    }
}
