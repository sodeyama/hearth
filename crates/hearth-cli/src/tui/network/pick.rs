use super::*;
use hearth_client::{capacity::Entry, managed::Account};
use std::path::PathBuf;

pub(super) struct Pick {
    template: PathBuf,
    out: PathBuf,
    selected: Vec<(String, Account)>,
    pending: bool,
    message: String,
}

impl Pick {
    pub(super) fn new((template, out): (PathBuf, PathBuf)) -> Self {
        Self {
            template,
            out,
            selected: Vec::new(),
            pending: false,
            message: "Choose members on this page only.".into(),
        }
    }
    pub(super) fn marked(&self, r: &Entry) -> bool {
        self.selected
            .iter()
            .any(|(s, a)| s == &r.slot && a == &r.owner)
    }
    pub(super) fn hint(&self) -> String {
        format!("{} selected   {}", self.selected.len(), self.message)
    }
    pub(super) fn complete(&mut self, route: &Route, reply: Option<&Snapshot>) {
        if !std::mem::take(&mut self.pending) {
            return;
        }
        let Some(s) = reply else {
            self.message = "No new view. No draft.".into();
            return;
        };
        let mut entries = Vec::new();
        for (slot, account) in &self.selected {
            let Some(row) = s
                .page
                .rows
                .iter()
                .find(|r| &r.slot == slot && &r.owner == account)
            else {
                self.message = "Selection changed. No draft. Press x to clear.".into();
                return;
            };
            entries.push((s, row));
        }
        self.message = match network::choose::save(route, &self.template, &self.out, &entries) {
            Ok(job) => format!(
                "Unsigned draft saved   {}   Review with hearth scope plan",
                job.review.job
            ),
            Err(_) => "No draft. Check template, count, profile and new path.".into(),
        }
    }
}

impl Browser {
    pub(super) fn choosing(&mut self, key: KeyCode, active: Option<&Snapshot>) -> Option<bool> {
        if self.detail.is_some() {
            return None;
        }
        let pos = active.map(|s| self.position(s));
        let p = self.pick.as_mut()?;
        if p.pending {
            return Some(false);
        }
        match key {
            KeyCode::Char('x') => {
                p.selected.clear();
                p.message = "Cleared".into();
            }
            KeyCode::Char(' ') => {
                let r = active?.page.rows.get(pos?)?;
                if let Some(i) = p.selected.iter().position(|(_, a)| a == &r.owner) {
                    p.selected.remove(i);
                    p.message = "Member removed".into();
                } else if p.selected.len() < 32 {
                    p.selected.push((r.slot.clone(), r.owner.clone()));
                    p.message = "Member selected. No machine pin.".into();
                } else {
                    p.message = "At most 32 members".into();
                }
            }
            KeyCode::Char('W') => {
                if p.selected.is_empty() {
                    p.message = "Select at least one member".into();
                } else if active.is_some() {
                    p.pending = true;
                    p.message = "Rechecking the selected members".into();
                    return Some(true);
                }
            }
            KeyCode::Char('[' | ']') if !p.selected.is_empty() => {
                p.message = "Clear this page with x before paging.".into();
            }
            _ => return None,
        }
        Some(false)
    }
}
