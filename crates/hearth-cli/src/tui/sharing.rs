use std::path::PathBuf;

use chrono::Utc;
use crossterm::event::KeyCode;

use super::channel::Channel;
use super::state::{Data, Link};
use crate::agent::live::fresh;
use crate::draft::{TTL, reference};

struct Grant {
    job: String,
    alias: String,
    expires: i64,
    channel: Channel,
}

#[derive(Default)]
pub struct Sharing {
    pub destination: Option<(PathBuf, u32)>,
    pub identity: Option<PathBuf>,
    confirming: Option<String>,
    grant: Option<Grant>,
    notice: Option<&'static str>,
}

fn observation(data: &Data, id: &str) -> Option<i64> {
    let at = data.observed?.timestamp();
    if data.link == Link::Online
        && data.scope.is_some()
        && !data.member.as_ref()?.suspended
        && fresh(at, Utc::now().timestamp())
        && data.job(id).is_some()
    {
        Some(at)
    } else {
        None
    }
}

impl Sharing {
    fn current(&self, data: &Data) -> bool {
        let Some(path) = self.identity.as_ref() else {
            return false;
        };
        std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024)
            && hearth_client::Credentials::load(path)
                .is_ok_and(|c| data.scope.as_ref() == Some(&c.identity))
    }

    pub fn revoke(&mut self) {
        self.confirming = None;
        if self.grant.take().is_some() {
            self.notice = Some("Reader disconnected. Press V on a job to grant access again.");
        }
    }

    pub fn cancel(&mut self) {
        self.confirming = None;
    }

    pub fn poll(&mut self, data: &Data) -> bool {
        if self
            .confirming
            .as_deref()
            .is_some_and(|id| observation(data, id).is_none())
        {
            self.confirming = None;
            self.notice = Some("Observation unavailable. Nothing shared.");
            return true;
        }
        let Some(grant) = &self.grant else {
            return false;
        };
        let at = observation(data, &grant.job);
        if let Some(at) = at
            && grant.expires > Utc::now().timestamp()
            && !grant.channel.expired()
        {
            let mut lost = false;
            grant.channel.poll(|| {
                if !self.current(data) {
                    lost = true;
                    return None;
                }
                let job = data.job(&grant.job)?;
                crate::agent::projection(job, &grant.alias, at, grant.expires)
            });
            if lost {
                self.revoke();
            }
            lost
        } else {
            self.revoke();
            true
        }
    }

    fn start(&self, data: &Data, job: String) -> Option<Grant> {
        let (path, uid) = self.destination.as_ref()?;
        if !self.current(data) {
            return None;
        }
        Some(Grant {
            expires: observation(data, &job)? + TTL,
            job,
            alias: reference().ok()?,
            channel: Channel::bind(path, *uid).ok()?,
        })
    }

    pub fn key(&mut self, key: KeyCode, data: &Data, target: Option<&str>) -> bool {
        use KeyCode::*;
        self.notice = None;
        if let Some(id) = self.confirming.take() {
            match key {
                Char('y' | 'Y') if Some(id.as_str()) == target => {
                    self.grant = self.start(data, id);
                    if self.grant.is_none() {
                        self.notice =
                            Some("Sharing failed. Check accounts, socket path and permissions.");
                    }
                }
                Esc => (),
                _ => self.confirming = Some(id),
            }
            return true;
        }
        if !matches!(key, Char('v' | 'V')) || self.grant.is_some() {
            return false;
        }
        let Some(id) = target else { return false };
        if self.destination.is_none() {
            self.notice =
                Some("Use --agent-socket + --reader-uid or hearth handoff --job ID --out FILE.");
        } else if observation(data, id).is_some() {
            self.confirming = Some(id.to_owned());
        } else {
            self.notice = Some("Need a fresh observation from your Guild. Nothing shared.");
        }
        true
    }

    pub fn banner(&self) -> String {
        if let (Some(g), Some((_, uid))) = (&self.grant, &self.destination) {
            return format!("SHARING  {}   uid {}   X revoke", g.job, uid);
        }
        self.notice
            .unwrap_or("V share selected job   /   Reader off")
            .into()
    }

    pub fn panel(&self) -> Option<Vec<String>> {
        let job = self.confirming.as_deref()?;
        let (_, uid) = self.destination.as_ref()?;
        Some(vec![
            "SHARE PROGRESS   /   one local account".into(),
            String::new(),
            format!("  Job       {job}"),
            format!("  Reader    Every process running as UID {uid}"),
            "  Access    Read-only counts, status and next action.".into(),
            "  Hidden    Identity, job text, prompts, artifacts and balance.".into(),
            "  Duration  Up to 15 minutes while this terminal stays open.".into(),
            String::new(),
            "  Grant only to an isolated account with no access to your".into(),
            "  key, inbox, shell or terminal. A copy cannot be recalled.".into(),
            String::new(),
            "  Y grant access   Esc cancel   X revoke at any time".into(),
        ])
    }
}
