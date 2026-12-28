use rusqlite::TransactionBehavior;
use serde_json::Value;

use super::error::{Fault, Result};
use super::grants::{self, Permit, Rule};
use super::operation::Operation;
use super::plan::{Change, Session};
use super::settings::{self, Profile};
use super::store::{self, Store};

impl Rule {
    fn change(&self, change: &Change, before: &Profile) -> Result<()> {
        let deny = Fault::Unavailable;
        match self {
            Self::Bootstrap { roles } => {
                if let Change::Setup {
                    roles: requested,
                    settings,
                } = change
                    && before.roles.is_empty()
                    && requested == roles
                    && settings.is_empty()
                {
                    return Ok(());
                }
                Err(deny)
            }
            Self::Setting {
                role,
                key,
                min,
                max,
            } => {
                let f = settings::field(key).map_err(|_| deny)?;
                if *role != f.role || !f.delegable || !before.roles.contains(role) {
                    return Err(deny);
                }
                let value = match change {
                    Change::Set { settings } if settings.len() == 1 => {
                        settings.get(key).ok_or(deny)?
                    }
                    Change::Unset { keys } if keys.len() == 1 && keys.contains(key) => &f.default,
                    _ => return Err(deny),
                };
                settings::check(&f, value).map_err(|_| deny)?;
                let value = value.as_u64().ok_or(deny)?;
                if (u64::from(*min)..=u64::from(*max)).contains(&value) {
                    Ok(())
                } else {
                    Err(deny)
                }
            }
        }
    }
}

impl Store {
    #[cfg(test)]
    fn delegate(
        &mut self,
        profile: &str,
        uid: u32,
        grant: &str,
        op: &Operation,
        now: i64,
    ) -> Result<Value> {
        self.delegate_checked(profile, uid, grant, op, || Ok(now))
    }
    pub fn delegate_checked(
        &mut self,
        profile: &str,
        uid: u32,
        grant: &str,
        op: &Operation,
        mut clock: impl FnMut() -> Result<i64>,
    ) -> Result<Value> {
        grants::separate(uid)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let permit = grants::lookup(&tx, grant)?;
        let now = clock()?;
        permit.active(uid, profile, now)?;
        let ctx = Session {
            db: &tx,
            name: profile,
            actor: grant,
            now,
            host: &self.installation,
            root: &self.root,
            scope: permit.rule.scope(),
        };
        permit.authorize(&ctx, op)?;
        let result = op.run(&ctx)?;
        let end = clock()?;
        if end < now {
            return Err(Fault::Unavailable);
        }
        permit.active(uid, profile, end)?;
        tx.commit()?;
        Ok(result)
    }
}

impl Permit {
    fn authorize(&self, ctx: &Session<'_>, op: &Operation) -> Result<()> {
        let deny = Fault::Unavailable;
        let settings = || store::load(ctx.db, ctx.name, None).map(|(_, p)| p);
        match op {
            Operation::Read {
                key: Some(k),
                role: None,
                local: false,
                ..
            } => {
                if let Rule::Setting { key, role, .. } = &self.rule
                    && k == key
                    && settings()?.roles.contains(role)
                    && settings::field(key)?.delegable
                {
                    return Ok(());
                }
                Err(deny)
            }
            Operation::Plan { change, .. } => self.rule.change(change, &settings()?),
            Operation::Status { id } => {
                ctx.request(id)?;
                Ok(())
            }
            Operation::Diff {
                ticket,
                local: false,
            }
            | Operation::Apply { ticket, .. }
            | Operation::Validate { ticket } => {
                let id = ticket["request_id"].as_str().ok_or(deny)?;
                let req = ctx.request(id)?;
                req.check(ctx, ticket)?;
                if req.outcome.is_some() {
                    return Ok(());
                }
                if req.approved || req.ticket["approval_required"] != false {
                    return Err(deny);
                }
                self.rule
                    .change(req.change.as_ref().ok_or(deny)?, &settings()?)
            }
            _ => Err(deny),
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::super::schema::Role;
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;
    const KEY: &str = "console.refresh_secs";
    fn plan(change: Change) -> Operation {
        Operation::Plan {
            change,
            expected: None,
        }
    }
    fn update(value: u64) -> Operation {
        plan(Change::Set {
            settings: [(KEY.into(), json!(value))].into(),
        })
    }
    fn rule() -> Rule {
        Rule::Setting {
            role: Role::Console,
            key: KEY.into(),
            min: 8,
            max: 12,
        }
    }
    #[test]
    fn bootstrap_is_for_one_isolated_user_one_profile_and_only_safe_defaults() {
        let owner = grants::owner_id().unwrap();
        if owner == 0 {
            assert!(grants::separate(42).is_err());
            return;
        }
        let uid = if owner == 42001 { 42002 } else { 42001 };
        let temp = tempdir().unwrap();
        let mut s = Store::open(&temp.path().join("box"), true).unwrap();
        let roles = [Role::Console, Role::Worker]
            .into_iter()
            .collect::<settings::Roles>();
        let issue = Rule::Bootstrap {
            roles: roles.clone(),
        };
        for bad in [0, u32::MAX, owner] {
            assert!(s.issue("solo", bad, 45, issue.clone(), 1).is_err());
        }
        let id = s.issue("solo", uid, 45, issue.clone(), 1).unwrap().id;
        let good = plan(Change::Setup {
            roles: roles.clone(),
            settings: Default::default(),
        });
        let mixed = plan(Change::Setup {
            roles,
            settings: [("console.broker".into(), json!("https://x.example"))].into(),
        });
        for (profile, user, action) in [
            ("wrong", uid, &good),
            ("solo", owner, &good),
            ("solo", uid, &mixed),
        ] {
            assert!(s.delegate(profile, user, &id, action, 2).is_err());
        }
        let ticket = s.delegate("solo", uid, &id, &good, 2).unwrap();
        let commit = Operation::Apply {
            ticket,
            setup: true,
        };
        let mut timing = [3, 46].into_iter();
        let too_late = s.delegate_checked("solo", uid, &id, &commit, || Ok(timing.next().unwrap()));
        assert_eq!(too_late, Err(Fault::Unavailable));
        assert!(store::load(&s.conn, "solo", None).is_ok_and(|(revision, _)| revision == 0));
        assert!(
            s.delegate_checked("solo", uid, &id, &commit, || Ok(46))
                .is_err()
        );
        let mut backwards = [3, 2].into_iter();
        assert!(
            s.delegate_checked("solo", uid, &id, &commit, || Ok(backwards.next().unwrap()))
                .is_err()
        );
        let ack = s.delegate("solo", uid, &id, &commit, 3).unwrap();
        assert_eq!(ack["intake"], "off");
        assert_eq!(s.delegate("solo", uid, &id, &commit, 4).unwrap(), ack);
        assert!(s.delegate("solo", uid, &id, &good, 4).is_err());
        assert!(s.issue("solo", uid, 45, issue, 4).is_err());
        assert_eq!(
            s.grants("solo", 4).unwrap()["grants"][0]["status"],
            "consumed"
        );
        assert!(s.delegate("solo", uid, &id, &commit, 46).is_err());
    }

    #[test]
    fn enforce_actions_values_roles_replay_and_revocation_inside_the_transaction() {
        let owner = grants::owner_id().unwrap();
        if owner == 0 {
            return;
        }
        let uid = if owner == 42001 { 42002 } else { 42001 };
        let tmp = tempdir().unwrap();
        let mut s = Store::open(&tmp.path().join("state"), true).unwrap();
        let setup = plan(Change::Setup {
            roles: [Role::Console, Role::Worker].into(),
            settings: [("console.identity".to_owned(), json!("/redacted/member"))].into(),
        });
        let ticket = s.owner("node", &setup, 1).unwrap();
        s.owner(
            "node",
            &Operation::Apply {
                ticket,
                setup: true,
            },
            2,
        )
        .unwrap();
        let id = s.issue("node", uid, 30, rule(), 3).unwrap().id;
        let run = |s: &mut Store, op: &Operation| s.delegate("node", uid, &id, op, 4);
        let read = |key: &str| Operation::Read {
            key: Some(key.into()),
            effective: true,
            local: false,
            role: None,
        };
        for op in [
            update(7),
            update(13),
            read("console.identity"),
            Operation::Export { local: true },
            Operation::Overview,
            plan(Change::Unset {
                keys: [KEY.into()].into(),
            }),
            plan(Change::Set {
                settings: [
                    (KEY.into(), json!(9)),
                    ("worker.poll_secs".into(), json!(9)),
                ]
                .into(),
            }),
            plan(Change::Restore { revision: 1 }),
        ] {
            assert_eq!(run(&mut s, &op), Err(Fault::Unavailable));
        }
        assert_eq!(run(&mut s, &read(KEY)).unwrap()["value"], 5);
        let ticket = run(&mut s, &update(12)).unwrap();
        assert!(!ticket.to_string().contains("worker"));
        assert!(
            run(
                &mut s,
                &Operation::Approve {
                    ticket: ticket.clone()
                }
            )
            .is_err()
        );
        let apply = Operation::Apply {
            ticket,
            setup: false,
        };
        assert!(s.delegate("node", uid, &id, &apply, 33).is_err());
        assert_eq!(run(&mut s, &apply).unwrap()["revision"], 2);
        assert_eq!(run(&mut s, &read(KEY)).unwrap()["value"], 12);
        let next = run(&mut s, &update(8)).unwrap();
        s.revoke("node", &id, 5).unwrap();
        for op in [
            Operation::Apply {
                ticket: next,
                setup: false,
            },
            apply,
            read(KEY),
        ] {
            assert_eq!(
                s.delegate("node", uid, &id, &op, 6),
                Err(Fault::Unavailable)
            );
        }
        assert_eq!(store::load(&s.conn, "node", None).unwrap().0, 2);
        let audit = s.audit("node").unwrap().to_string();
        assert!(
            audit.contains(KEY) && audit.contains("revoke") && !audit.contains("redacted/member")
        );
    }
}
