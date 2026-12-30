use super::inventory::{Inventory, Route};
use crossterm::event::KeyCode;
use hearth_cli::setup::owner::Delivery;
use hearth_cli::setup::store;
use hearth_client::device::{Response, Scope};
use std::thread::{self, JoinHandle};

struct Prompt {
    route: Route,
    scope: Scope,
    name: Option<String>,
}

impl Prompt {
    fn valid(&self, list: &Inventory) -> bool {
        if self.route != list.route || list.devices.is_none() {
            return false;
        }
        list.rows().iter().any(|d| {
            d.revoked_at.is_none()
                && match &self.scope {
                    Scope::All => true,
                    Scope::One { target } => {
                        &d.target == target && list.labels.get(&target.id) == self.name.as_ref()
                    }
                }
        })
    }
    fn send(self, id: String) -> Outcome {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return Outcome::NotSent;
        };
        runtime.block_on(async {
            match self.route.stop(&id, self.scope).await {
                Ok((
                    Response::Stop {
                        revision, targets, ..
                    },
                    _,
                )) => Outcome::Delivered {
                    acknowledged: targets
                        .iter()
                        .filter(|d| d.closed_through >= revision)
                        .count(),
                    total: targets.len(),
                },
                Err(error) => match error.delivery {
                    Delivery::NotSent => Outcome::NotSent,
                    Delivery::Refused => Outcome::Denied,
                    Delivery::Unknown => Outcome::Unconfirmed,
                },
                _ => Outcome::Unconfirmed,
            }
        })
    }
}

enum Outcome {
    NotSent,
    Denied,
    Unconfirmed,
    Delivered { acknowledged: usize, total: usize },
}

struct Request {
    route: Route,
    id: String,
    task: Option<JoinHandle<Outcome>>,
    response: Option<Outcome>,
    observed: Option<(usize, usize)>,
}

impl Request {
    fn update(&mut self, view: &Inventory) {
        let current = match view.recent.iter().find(|s| s.request_id == self.id) {
            Some(item) => item.acknowledged(),
            None => view
                .route
                .saved(&self.id)
                .ok()
                .flatten()
                .and_then(|item| item.acknowledged()),
        };
        self.observed = self.observed.max(current);
    }
}

#[derive(Default)]
pub struct Controls {
    prompt: Option<Prompt>,
    last: Option<Request>,
    notice: Option<&'static str>,
}

impl Controls {
    pub fn cancel(&mut self) {
        self.prompt = None;
        self.notice = None;
    }
    pub fn observe(&mut self, view: Option<&Inventory>) {
        if self
            .prompt
            .as_ref()
            .is_some_and(|p| view.is_none_or(|v| !p.valid(v)))
        {
            self.prompt = None;
            self.notice = Some("Device changed. Stop cancelled.");
        }
        if self
            .last
            .as_ref()
            .is_some_and(|s| view.is_some_and(|v| v.route != s.route))
        {
            self.last = None;
        }
        if let Some(last) = &mut self.last
            && let Some(view) = view
            && view.route == last.route
        {
            last.update(view);
        }
    }
    pub fn poll(&mut self) -> bool {
        if let Some(last) = &mut self.last
            && last.task.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(task) = last.task.take()
        {
            last.response = Some(task.join().unwrap_or(Outcome::Unconfirmed));
            return true;
        }
        false
    }
    pub fn key(&mut self, key: KeyCode, view: &Inventory, cursor: Option<&str>) -> bool {
        use KeyCode::Char;
        self.notice = None;
        if let Some(request) = self.prompt.take() {
            if key == Char('Y') && request.valid(view) {
                let Ok(id) = store::id() else {
                    self.notice = Some("Not sent. Request ID unavailable.");
                    return true;
                };
                let route = request.route.clone();
                let worker_id = id.clone();
                let spawn = thread::Builder::new()
                    .name("stop-device".into())
                    .spawn(move || request.send(worker_id));
                self.last = Some(Request {
                    route,
                    id,
                    task: spawn.ok(),
                    response: None,
                    observed: None,
                });
            }
            return key != Char('!');
        }
        if !matches!(key, Char('S' | 'A')) {
            return false;
        }
        if self.last.as_ref().is_some_and(|l| l.task.is_some()) {
            self.notice = Some("Waiting for a signed reply.");
            return true;
        }
        let scope = if key == Char('S') {
            let Some(device) = view
                .rows()
                .iter()
                .find(|d| Some(d.target.id.as_str()) == cursor)
            else {
                self.notice = Some("Select a device first.");
                return true;
            };
            Scope::One {
                target: device.target.clone(),
            }
        } else {
            Scope::All
        };
        let prompt = Prompt {
            name: match &scope {
                Scope::One { target } => view.labels.get(&target.id).cloned(),
                Scope::All => None,
            },
            route: view.route.clone(),
            scope,
        };
        if prompt.valid(view) {
            self.prompt = Some(prompt);
        } else {
            self.notice = Some("No active target. No stop sent.")
        }
        true
    }
    pub fn hint(&self) -> Option<String> {
        if let Some(p) = &self.prompt {
            return Some(match &p.scope {
                Scope::One { target } => format!(
                    "Close intake {} g{}? Y yes  Esc cancel",
                    target.id, target.generation
                ),
                Scope::All => {
                    "Close intake on ALL your devices including offline? Y yes  Esc cancel".into()
                }
            });
        }
        self.notice.map(str::to_owned)
    }
    pub fn status(&self, view: &Inventory) -> Option<String> {
        let last = self.last.as_ref().filter(|s| s.route == view.route)?;
        let saved = view.recent.iter().find(|item| item.request_id == last.id);
        let counts = last.observed.max(saved.and_then(|s| s.acknowledged()));
        let state = match last.response.as_ref() {
            None if last.task.is_some() => "sending".into(),
            None | Some(Outcome::NotSent) => "not sent".into(),
            Some(Outcome::Denied) => "refused".into(),
            Some(Outcome::Unconfirmed) => counts.map_or_else(
                || "delivery unconfirmed".into(),
                |(ack, n)| control_status(ack, n),
            ),
            Some(Outcome::Delivered {
                acknowledged,
                total,
            }) => {
                let ack = counts.map_or(*acknowledged, |(n, _)| n.max(*acknowledged));
                control_status(ack, *total)
            }
        };
        Some(format!("Stop {}   {state}", last.id))
    }
}

fn control_status(ack: usize, total: usize) -> String {
    hearth_client::managed::Counts::control_only(ack, total).map_or_else(
        || "delivery unconfirmed".to_owned(),
        |c| {
            format!(
                "{ack}/{total} acknowledged  exit {}/{total}",
                c.execution_confirmed
            )
        },
    )
}
