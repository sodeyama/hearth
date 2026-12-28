use crossterm::event::KeyCode;

use super::demo::{self, WRITERS};
use super::state::{Data, Link, Page, Supply, View};

#[derive(Default)]
pub struct Practice {
    multiple: bool,
    selected: Vec<&'static str>,
    pending: Vec<&'static str>,
    submitted: Vec<&'static str>,
    question: Option<Prompt>,
    note: Option<&'static str>,
    guilds: bool,
}

#[derive(Copy, Clone)]
enum Prompt {
    Discard,
    Submit,
    Offer,
}

impl Practice {
    pub fn action(
        &mut self,
        key: KeyCode,
        data: &mut Data,
        view: &mut View,
        cursor: Option<&str>,
    ) -> bool {
        use KeyCode::*;
        self.note = None;
        if key == Char('!') {
            self.question = None;
            if data.supply == Supply::Running {
                data.supply = Supply::Stopping;
            }
            return true;
        }
        if let Some(prompt) = self.question {
            if matches!(key, Char('y' | 'Y')) {
                self.question = None;
                match prompt {
                    Prompt::Discard => {
                        self.multiple = !self.multiple;
                        self.selected.clear();
                    }
                    Prompt::Offer => data.supply = Supply::Running,
                    Prompt::Submit => {
                        if !data.proposals.is_empty() && data.job("J44").is_none() {
                            self.submitted = self.writers();
                            self.pending.clear();
                            data.proposals.clear();
                            data.jobs.insert(0, demo::example("J44", 4, 0));
                            *view = View::at(Page::Jobs, Some("J44"), "Simulated submission");
                        }
                    }
                }
            } else if matches!(key, Esc | Char('r' | 'R')) {
                self.question = None;
            }
            return true;
        }
        if data.link != Link::Online {
            return false;
        }
        match (view.page, key) {
            (Page::Network, Char('g' | 'G')) => self.guilds = !self.guilds,
            (Page::Network, Char('m' | 'M')) => {
                if self.selected.is_empty() {
                    self.multiple = !self.multiple
                } else {
                    self.question = Some(Prompt::Discard)
                }
            }
            (Page::Network, Char(' ')) => {
                let Some((name, _)) = WRITERS.iter().find(|(id, _)| Some(*id) == cursor) else {
                    return true;
                };
                if let Some(index) = self.selected.iter().position(|n| n == name) {
                    self.selected.remove(index);
                } else if !matches!(*name, "Jo" | "Kai") {
                    self.note = Some("Unavailable. Select a ready writer.");
                } else if !self.multiple && !self.selected.is_empty() {
                    self.note = Some("Deselect the first writer or switch to a list.");
                } else {
                    self.selected.push(name);
                }
            }
            (Page::Network, Enter) => {
                if self.selected.is_empty() {
                    self.note = Some("Select a ready writer with Space first.");
                } else if !data.proposals.is_empty() {
                    self.note = Some("Review the current draft on 3 before creating another.");
                } else if data.job("J44").is_some() {
                    self.note = Some("This example is complete. Restart the demo to try again.");
                } else {
                    self.pending = self.selected.clone();
                    demo::add_draft(data);
                    *view = View::at(Page::Review, Some("D7"), "Review your selection");
                }
            }
            (Page::Review, Enter) if view.detail.is_some() && !data.proposals.is_empty() => {
                self.question = Some(Prompt::Submit);
            }
            (Page::Review, Char('r' | 'R')) if view.detail.is_some() => {
                data.proposals.clear();
                self.pending.clear();
                *view = View::at(Page::Review, None, "Draft rejected. Nothing sent.");
            }
            (Page::Mac, Char('s' | 'S')) if data.supply == Supply::Off => {
                self.question = Some(Prompt::Offer)
            }
            _ => return false,
        }
        true
    }

    fn writers(&self) -> Vec<&'static str> {
        if self.pending.is_empty() {
            vec!["Jo"]
        } else {
            self.pending.clone()
        }
    }

    pub fn render(&self, lines: &mut Vec<String>, data: &Data, view: &View, cursor: Option<&str>) {
        if data.link != Link::Online {
            return;
        }
        match view.page {
            Page::Network => {
                lines.truncate(2);
                let mode = if self.multiple {
                    "Allowlist"
                } else {
                    "Named writer"
                };
                lines.push(format!(
                    "    Circle  <==== mutual approval ====>  Studio      {mode}"
                ));
                lines.push("    Writer      Chip     Offered  Slots      Availability".into());
                for (name, details) in WRITERS {
                    let mark = if self.selected.contains(&name) {
                        "x"
                    } else {
                        " "
                    };
                    let arrow = if cursor == Some(name) { ">" } else { " " };
                    lines.push(format!("{arrow} [{mark}] {name:<9} {details}"));
                }
                lines.push(String::new());
                if self.guilds {
                    lines.push(
                        "Circle checks results. Studio forwards work to selected writers.".into(),
                    );
                    lines.push(
                        "3 eligible auditors in the example, excluding the requester.".into(),
                    );
                }
                lines.push(format!("    Selected   {}", self.selected.join(" + ")));
                lines.push("    Space select    M change mode    G Guilds    Enter draft".into());
            }
            Page::Review if view.detail.is_some() && !data.proposals.is_empty() => {
                lines.extend([
                    format!(
                        "    Circle -> Studio     Only {}",
                        self.writers().join(", ")
                    ),
                    "    Arithmetic evaluation   /   4 shards   /   100% recheck".into(),
                    "    Estimate 4.00 NCU    Escrow 1.00 NCU    Extra checks possible".into(),
                    "    CC0-1.0   hf://datasets/example/math   within 72h".into(),
                    "    Enter review decision    R reject".into(),
                ]);
            }
            Page::Mac => {
                lines.push(
                    match data.supply {
                        Supply::Off => "No compute shared. Press S to try one simulated slot.",
                        Supply::Running => {
                            "One simulated slot active. Press ! anywhere to stop intake."
                        }
                        Supply::Stopping => "Intake closed. Press N to simulate a confirmed stop.",
                    }
                    .into(),
                );
            }
            Page::Jobs | Page::Results if view.detail.as_deref() == Some("J44") => {
                let Some(j) = data.job("J44") else { return };
                if j.shards.open > 0 && !self.submitted.is_empty() {
                    let step = j.shards.verified as usize;
                    let writer = self.submitted[step % self.submitted.len()];
                    lines.push(format!(
                        "    Circle  ---->  Studio    {writer}   #{:02}  running",
                        step + 1
                    ));
                }
            }
            _ => (),
        }
        if let Some(prompt) = self.question {
            let label = match prompt {
                Prompt::Offer => "Offer one simulated slot?",
                Prompt::Discard => "Clear current selection and change mode?",
                Prompt::Submit => "Run the simulated experiment?",
            };
            lines.push(format!("> {label}   Y confirm   Esc back"));
        }
        if let Some(note) = self.note {
            lines.push(format!("> {note}"));
        }
    }
}
