use crate::remote::Connection;
pub use hearth_cli::setup::owner::Route;
use hearth_cli::setup::owner::Stop;
use hearth_client::control::ControllerClock;
use hearth_client::device::{Command, Device, Response};
use hearth_core::Identity;

pub struct Inventory {
    pub route: Route,
    pub labels: hearth_cli::setup::owner::Labels,
    pub recent: Vec<Stop>,
    pub pending: Option<Stop>,
    pub devices: Option<(ControllerClock, Vec<Device>)>,
}

pub fn focus(
    data: &super::state::Data,
    id: Option<&str>,
    generation: Option<u32>,
    fallback: super::state::View,
) -> super::state::View {
    use super::state::{Page, View};
    let Some(id) = id else { return fallback };
    let Some(d) = data.inventory.as_ref().and_then(|v| v.lookup(id)) else {
        return View::at(Page::Missing, None, "Device unavailable");
    };
    if generation.is_some_and(|n| n != d.target.generation) {
        return View::at(Page::Missing, None, "Device generation changed");
    }
    View::at(Page::Mac, Some(id), "Selected device")
}

impl Inventory {
    pub fn lookup(&self, id: &str) -> Option<&Device> {
        self.rows().iter().find(|d| d.target.id == id)
    }
    pub fn same_target(&self, next: &Self, id: &str) -> bool {
        self.route == next.route
            && self
                .lookup(id)
                .zip(next.lookup(id))
                .is_some_and(|(old, new)| old.target == new.target)
    }
    pub fn label(&self, id: &str) -> Option<String> {
        self.lookup(id).map(|d| {
            format!(
                "Device {}   generation {}{}",
                d.target.id,
                d.target.generation,
                self.labels
                    .get(id)
                    .map(|name| format!("   [{name}]"))
                    .unwrap_or_default()
            )
        })
    }

    pub async fn read(conn: &Connection, member: &Identity, online: bool) -> Option<Self> {
        let (route, client) = Route::current(conn.profile.as_deref()?)?;
        if route.url != conn.broker || route.identity != conn.identity || &route.owner != member {
            return None;
        }
        let devices = if !online {
            None
        } else {
            match client.observe(Command::List).await {
                Ok((Response::Inventory { devices }, clock)) => Some((clock, devices)),
                _ => None,
            }
        };
        let mut refreshed = Vec::new();
        if devices.is_some() {
            let mut checked = None;
            for _ in 0..2 {
                let Some(next) = route.pending_stop().ok()? else {
                    break;
                };
                if checked.as_ref() == Some(&next.request_id) {
                    break;
                }
                if route.progress(&next.request_id).await.is_err() {
                    break;
                }
                if let Ok(mut entry) = route.recent(Some(&next.request_id)) {
                    refreshed.append(&mut entry)
                }
                checked = Some(next.request_id);
            }
        }
        let pending = route.pending_stop().ok()?;
        let mut recent = route.recent(None).ok()?;
        recent.extend(refreshed);
        if Route::current(&route.name)?.0 != route {
            return None;
        }
        let labels = devices
            .as_ref()
            .and_then(|(_, rows)| route.labels(rows).ok())
            .unwrap_or_default();
        Some(Self {
            route,
            labels,
            devices,
            recent,
            pending,
        })
    }
    pub fn rows(&self) -> &[Device] {
        self.devices
            .as_ref()
            .map(|(_, rows)| rows.as_slice())
            .unwrap_or_default()
    }
    pub fn waiting(&self) -> bool {
        self.pending.is_some()
            || self
                .rows()
                .iter()
                .any(|d| d.revoked_at.is_none() && d.closed_through < d.stop_revision)
    }
    pub fn notice(&self) -> Option<String> {
        if let Some(stop) = &self.pending {
            let state = stop.counts().map_or_else(
                || "delivery unconfirmed".to_owned(),
                |c| {
                    format!(
                        "{}/{} acknowledged  exit {}/{}",
                        c.intake_closed, c.total, c.execution_confirmed, c.total
                    )
                },
            );
            Some(format!("Stop pending   {}   {state}", stop.request_id))
        } else if self.waiting() {
            Some("Stop pending   Review device confirmations on tab 4".into())
        } else {
            None
        }
    }

    pub fn panel(&self, out: &mut Vec<String>, target: Option<&str>) {
        out.push(format!("  Owner   {}", self.route.owner.canonical_id()));
        if target.is_none()
            && let Some(c) = self
                .pending
                .as_ref()
                .or_else(|| self.recent.first())
                .and_then(Stop::counts)
        {
            out.push(format!(
                "  Intake closed {}/{}   Execution stopped {}/{}   Handback {}/{}",
                c.intake_closed,
                c.total,
                c.execution_confirmed,
                c.total,
                c.handback_confirmed,
                c.total
            ));
        }
        if target.is_none()
            && self.pending.is_none()
            && let Some(last) = self.recent.first()
        {
            out.push(format!(
                "  Last saved stop   {}   {}",
                last.request_id,
                last.state()
            ));
        }
        if let Some(id) = target {
            if let Some(label) = self.label(id)
                && let Some(d) = self.lookup(id)
            {
                out.push(format!("04  {label}"));
                let state = if d.revoked_at.is_some() {
                    "revoked"
                } else if self
                    .devices
                    .as_ref()
                    .is_some_and(|(clock, _)| clock.fresh(d))
                {
                    "connected"
                } else if d.last_seen.is_none() {
                    "never seen"
                } else {
                    "stale"
                };
                out.push(format!("  Presence {state}   /   managed intake OFF"));
                out.push(format!(
                    "  Stop acknowledgement {} of {}   /   Execution status unverified",
                    d.closed_through, d.stop_revision
                ));
            }
            return;
        }
        let Some((clock, devices)) = &self.devices else {
            out.push("04  Private devices   /   No verified reply. Status unknown.".into());
            return;
        };
        let now = clock.now();
        let recent = devices.iter().filter(|d| clock.fresh(d)).count();
        out.push(format!(
            "04  Private devices   /   {recent} of {} reporting   /   managed intake OFF",
            devices.len()
        ));
        if devices.is_empty() {
            out.push("No devices yet. Run hearth device enroll on a worker.".into());
            return;
        }
        out.push(format!(
            "  {:<15}{:<13}{:<5}{:<11}{:<12}{:<5}Closed through",
            "Device ID", "Local name", "Gen", "Presence", "Seen", "Free"
        ));
        for d in devices {
            let fresh = clock.fresh(d);
            let state = if d.revoked_at.is_some() {
                "revoked"
            } else if fresh {
                "connected"
            } else if d.last_seen.is_none() {
                "never"
            } else {
                "stale"
            };
            let seen = d
                .last_seen
                .filter(|at| *at <= clock.observed())
                .and_then(|v| now.checked_sub(v))
                .filter(|age| *age >= 0)
                .map_or_else(|| "--".into(), |age| format!("{age}s ago"));
            let free = if fresh { "0" } else { "?" };
            let stop = if d.stop_revision == 0 {
                "--".into()
            } else {
                format!(
                    "{}/{}{}",
                    d.closed_through,
                    d.stop_revision,
                    if d.closed_through < d.stop_revision {
                        " pending"
                    } else {
                        " ack"
                    }
                )
            };
            out.push(format!(
                "  {:<15}{:<13}{:<5}{state:<11}{seen:<12}{free:<5}{stop}",
                &d.target.id[..14],
                self.labels.get(&d.target.id).map_or("--", String::as_str),
                d.target.generation
            ));
        }
    }
}
