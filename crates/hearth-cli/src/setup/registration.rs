use hearth_client::auth::sha256_hex;
use hearth_core::SigningPayload;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

use super::{
    error::{Fault, Result},
    schema::Role,
    store::{self, decode, encode},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Install,
    Enable,
    Start,
    Stop,
    Restart,
    Disable,
    Remove,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Login {
    pub controller_key_digest: Option<String>,
    pub id: String,
    pub revision: u32,
    pub home: String,
    pub content: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Registration {
    pub id: String,
    pub image: String,
    pub login: Option<Login>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Launch {
    pub controller_key_digest: Option<String>,
    pub request: String,
    pub previous: Option<String>,
    pub revision: u32,
    pub expires: i64,
    pub restart: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Record {
    pub last: Option<String>,
    pub installed: Option<Registration>,
    pub launch: Option<Launch>,
    pub acknowledged: Option<(String, String)>,
}

pub fn image(root: &Path) -> Result<String> {
    let path = std::env::current_exe()?.canonicalize()?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = rustix::process::geteuid().as_raw();
        if owner == 0 {
            return Err(Fault::Unavailable);
        }
        for ancestor in path.ancestors() {
            let meta = ancestor.symlink_metadata()?;
            let sticky = meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o1000 != 0;
            if !(meta.uid() == owner || meta.uid() == 0) || (!sticky && meta.mode() & 0o022 != 0) {
                return Err(Fault::Unavailable);
            }
        }
    }
    let mut input = std::fs::File::open(&path)?;
    let mut hasher = Sha256::new();
    let mut block = [0; 65536];
    loop {
        use std::io::Read;
        let n = input.read(&mut block)?;
        if n == 0 {
            break;
        }
        hasher.update(&block[..n]);
    }
    let data = SigningPayload::new("hearth/local-service/v1")
        .field(root.as_os_str().as_encoded_bytes())
        .field(path.as_os_str().as_encoded_bytes())
        .field(hasher.finalize());
    Ok(sha256_hex(data.as_bytes()))
}

impl Record {
    pub fn load(db: &Connection, name: &str, role: Role) -> Result<Self> {
        if !store::name_ok(name) || role == Role::Console {
            return Err(Fault::Input("role"));
        }
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='registrations')",[],|r|r.get::<_,bool>(0))?{
        return Ok(Self::default())
    }
        let data = db
            .query_row(
                "SELECT body FROM registrations WHERE name=?1 AND role=?2",
                params![name, role.name()],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        data.as_deref()
            .map(decode)
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub fn save(&self, db: &Connection, name: &str, role: Role) -> Result<()> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS registrations(
       name TEXT NOT NULL, role TEXT NOT NULL, body TEXT NOT NULL,PRIMARY KEY(name,role))",
        )?;
        db.execute(
            "INSERT OR REPLACE INTO registrations VALUES(?1,?2,?3)",
            params![name, role.name(), encode(self)?],
        )?;
        Ok(())
    }

    pub fn summary(&self, current: u32) -> Value {
        let login = self.installed.as_ref().and_then(|e| e.login.as_ref());
        json!({"installed":self.installed.is_some(),"last_operation":self.last,
           "login_registered":login.is_some_and(|v|v.enabled),
           "login_revision":login.map(|l|l.revision),
           "login_needs_review":login.is_some_and(|l|!l.enabled||l.revision!=current)})
    }

    pub fn installed(&self) -> Result<&Registration> {
        self.installed.as_ref().ok_or(Fault::Unavailable)
    }

    pub fn eligible(
        &self,
        action: Action,
        fingerprint: &str,
        live: Option<bool>,
        autostart: bool,
    ) -> Result<()> {
        use Action::*;
        if action == Install {
            if self.installed.is_some() || live != Some(false) {
                return Err(Fault::Conflict);
            }
            return Ok(());
        }
        let entry = self.installed()?;
        if matches!(action, Start | Restart | Enable) && entry.image != fingerprint {
            return Err(Fault::Conflict);
        }
        match action {
            Start if live == Some(false) => Ok(()),
            Stop | Restart if live == Some(true) => Ok(()),
            Enable if entry.login.is_none() && autostart => Ok(()),
            Disable if entry.login.is_some() => Ok(()),
            Remove if entry.login.is_none() && live == Some(false) => Ok(()),
            _ => Err(Fault::Conflict),
        }
    }

    pub fn activate(
        &mut self,
        event: &Activation<'_>,
        context: Check<'_>,
        instance: &str,
    ) -> Result<()> {
        let registration = self.installed()?;
        if registration.image != context.image {
            return Err(Fault::Conflict);
        }
        match event {
            Activation::Login(id) => {
                let login = registration.login.as_ref().ok_or(Fault::Unavailable)?;
                if login.controller_key_digest.as_deref() != context.controller_key_digest
                    || login.id != *id
                    || !login.enabled
                    || login.revision != context.revision
                    || !context.autostart
                    || context.unconfirmed_stop
                {
                    return Err(Fault::Conflict);
                }
            }
            Activation::Request(id) => {
                let launch = self.launch.as_ref().ok_or(Fault::Unavailable)?;
                if launch.controller_key_digest.as_deref() != context.controller_key_digest
                    || launch.request != *id
                    || self.last.as_deref() != Some(*id)
                    || launch.previous.as_deref() != context.previous
                    || launch.revision != context.revision
                    || launch.expires <= context.now
                    || (launch.restart && !context.stopped)
                {
                    return Err(Fault::Conflict);
                }
                self.acknowledged = Some((launch.request.clone(), instance.to_owned()));
            }
        }
        self.launch = None;
        Ok(())
    }
}

pub enum Activation<'a> {
    Request(&'a str),
    Login(&'a str),
}
pub struct Check<'a> {
    pub controller_key_digest: Option<&'a str>,
    pub now: i64,
    pub image: &'a str,
    pub revision: u32,
    pub autostart: bool,
    pub previous: Option<&'a str>,
    pub stopped: bool,
    pub unconfirmed_stop: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_child_may_start_after_an_acknowledged_stop() {
        let entry = Registration {
            id: "test".into(),
            image: "binary".into(),
            login: None,
        };
        let request = Launch {
            controller_key_digest: Some("approved".into()),
            request: "id".into(),
            previous: Some("old".into()),
            revision: 2,
            expires: 40,
            restart: true,
        };
        let mut rec = Record {
            installed: Some(entry),
            last: Some("id".into()),
            launch: Some(request),
            ..Default::default()
        };
        let check = || Check {
            controller_key_digest: Some("approved"),
            now: 30,
            image: "binary",
            revision: 2,
            autostart: false,
            previous: Some("old"),
            stopped: true,
            unconfirmed_stop: false,
        };
        let run = Activation::Request("id");
        for bad in [
            Check {
                controller_key_digest: Some("other"),
                ..check()
            },
            Check {
                controller_key_digest: None,
                ..check()
            },
            Check {
                image: "other",
                ..check()
            },
            Check {
                revision: 3,
                ..check()
            },
            Check { now: 40, ..check() },
            Check {
                previous: Some("replaced"),
                ..check()
            },
            Check {
                stopped: false,
                ..check()
            },
        ] {
            assert_eq!(rec.activate(&run, bad, "new"), Err(Fault::Conflict))
        }
        assert!(
            rec.activate(&Activation::Request("other"), check(), "new")
                .is_err()
        );
        rec.activate(&run, check(), "new").unwrap();
        assert_eq!(rec.acknowledged, Some(("id".into(), "new".into())));
        assert!(rec.activate(&run, check(), "third").is_err());
    }
    #[test]
    fn login_is_a_separate_bound_decision() {
        let mut state = Record::default();
        assert!(
            state
                .eligible(Action::Start, "exe", Some(false), false)
                .is_err()
        );
        state
            .eligible(Action::Install, "exe", Some(false), false)
            .unwrap();
        state.installed = Some(Registration {
            id: "installed".into(),
            image: "exe".into(),
            login: None,
        });
        assert!(
            state
                .eligible(Action::Enable, "exe", Some(false), false)
                .is_err()
        );
        state
            .eligible(Action::Enable, "exe", Some(false), true)
            .unwrap();
        state.installed.as_mut().unwrap().login = Some(Login {
            controller_key_digest: Some("approved".into()),
            id: "at-login".into(),
            revision: 4,
            home: "home".into(),
            content: "unit".into(),
            enabled: true,
        });
        assert!(
            state
                .eligible(Action::Remove, "exe", Some(false), true)
                .is_err()
        );
        let attempt = |state: &mut Record, id: &str, revision, autostart| {
            state.activate(
                &Activation::Login(id),
                Check {
                    controller_key_digest: Some("approved"),
                    now: 40,
                    image: "exe",
                    revision,
                    autostart,
                    previous: None,
                    stopped: true,
                    unconfirmed_stop: false,
                },
                "new",
            )
        };
        assert_eq!(
            state.activate(
                &Activation::Login("at-login"),
                Check {
                    controller_key_digest: Some("approved"),
                    now: 40,
                    image: "exe",
                    revision: 4,
                    autostart: true,
                    previous: Some("old"),
                    stopped: false,
                    unconfirmed_stop: true
                },
                "new"
            ),
            Err(Fault::Conflict)
        );
        assert!(attempt(&mut state, "old", 4, true).is_err());
        assert!(attempt(&mut state, "at-login", 4, false).is_err());
        assert!(attempt(&mut state, "at-login", 5, true).is_err());
        assert!(
            state
                .activate(
                    &Activation::Login("at-login"),
                    Check {
                        controller_key_digest: Some("changed"),
                        now: 40,
                        image: "exe",
                        revision: 4,
                        autostart: true,
                        previous: None,
                        stopped: true,
                        unconfirmed_stop: false
                    },
                    "new"
                )
                .is_err()
        );
        attempt(&mut state, "at-login", 4, true).unwrap();
    }
}
