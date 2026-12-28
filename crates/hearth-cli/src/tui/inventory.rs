use crate::remote::Connection;
pub use hearth_cli::setup::owner::Route;
use hearth_cli::setup::owner::Stop;
use hearth_client::control::ControllerClock;
use hearth_client::device::{Command, Device, Response};
use hearth_core::Identity;

pub struct Inventory {
    pub route: Route,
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
                "Device {}   generation {}",
                d.target.id, d.target.generation
            )
        })
    }

    pub async fn read(conn: &Connection, member: &Identity) -> Option<Self> {
        let (route, client) = Route::current(conn.profile.as_deref()?)?;
        if route.url != conn.broker || route.identity != conn.identity || &route.owner != member {
            return None;
        }
        let devices = match client.observe(Command::List).await {
            Ok((Response::Inventory { devices }, clock)) => Some((clock, devices)),
            _ => None,
        };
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
                checked = Some(next.request_id);
            }
        }
        let pending = route.pending_stop().ok()?;
        let recent = route.recent(None).ok()?;
        if Route::current(&route.name)?.0 != route {
            return None;
        }
        Some(Self {
            route,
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
    pub fn panel(&self, out: &mut Vec<String>, target: Option<&str>) {
        out.push(format!("  Owner   {}", self.route.owner.canonical_id()));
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
                    "  Stop acknowledgement {} of {}",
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
        out.push("  Device ID        Gen    Presence     Seen        Free   Closed through".into());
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
                "{:<17}{:<7}{state:<13}{seen:<12}{free:<7}{stop}",
                &d.target.id[..14],
                d.target.generation
            ));
        }
    }
}
