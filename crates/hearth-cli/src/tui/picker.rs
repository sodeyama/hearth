use super::terminal::Screen;
use crate::managed::{Draft, review, target_mode};
use crossterm::event::KeyCode;
use std::{io, path::Path, process::ExitCode, time::Duration};

struct Picker {
    draft: Draft,
    cursor: usize,
    selected: Vec<String>,
    details: Option<Vec<String>>,
    offset: usize,
    message: &'static str,
}

impl Picker {
    fn load(template: &Path, inventory: &Path, selected: &[String]) -> Option<Self> {
        let draft = Draft::read(template, inventory).ok()?;
        if !selected.is_empty() {
            draft.review(selected).ok()?;
        }
        Some(Self {
            draft,
            cursor: 0,
            selected: selected.to_vec(),
            details: None,
            offset: 0,
            message: "",
        })
    }
    fn roster(&self) -> Vec<String> {
        let list = &self.draft.inventory;
        let count = self.selected.len();
        let mut lines = vec![
            "hearth   /   My experiments   /   Choose devices".into(),
            format!(
                "{}   {} enrolled in this file",
                list.owner.member,
                list.devices.len()
            ),
            "OFFLINE   Snapshot only. Availability and consent unknown.".into(),
            format!(
                "{} selected   {}   No signature or submission",
                count,
                target_mode(count)
            ),
        ];
        if list.devices.is_empty() {
            lines.push("No enrolled devices in this inventory.".into());
        }
        for (i, d) in list.devices.iter().enumerate() {
            let focus = if self.cursor == i { ">" } else { " " };
            let mark = if self.selected.contains(&d.target.id) {
                "x"
            } else {
                " "
            };
            lines.push(format!(
                "{focus} [{mark}] {}   generation {}",
                d.target.id, d.target.generation
            ));
        }
        lines
    }

    fn choose(&mut self, key: KeyCode) {
        let devices = &self.draft.inventory.devices;
        self.message = "";
        let Some(item) = devices.get(self.cursor) else {
            return;
        };
        let id = &item.target.id;
        match key {
            KeyCode::Char('j') | KeyCode::Down => {
                self.cursor = (self.cursor + 1).min(devices.len() - 1)
            }
            KeyCode::Char('k') | KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = devices.len() - 1,
            KeyCode::Char('x') => self.selected.clear(),
            KeyCode::Char('1') => self.selected = vec![id.clone()],
            KeyCode::Char(' ') => {
                if let Some(i) = self.selected.iter().position(|v| v == id) {
                    self.selected.remove(i);
                } else if self.selected.len() < 32 {
                    self.selected.push(id.clone());
                } else {
                    self.message = "Choose at most 32 devices.";
                }
            }
            KeyCode::Enter if self.selected.is_empty() => {
                self.message = "Select a device with Space first."
            }
            KeyCode::Enter => match self.draft.review(&self.selected) {
                Ok(p) => {
                    self.details = Some(review(&p));
                    self.offset = 0;
                }
                Err(_) => self.message = "Invalid template or inventory. Cannot preview.",
            },
            _ => {}
        }
    }

    fn interactive(mut self) -> io::Result<()> {
        let screen = Screen::enter()?;
        let mut last = Vec::new();
        loop {
            let (width, height) = crossterm::terminal::size()?;
            let cols = usize::from(width.min(500));
            let rows = usize::from(height.min(250).saturating_sub(1));
            let mut max = 0;
            let (mut frame, hint) = if let Some(lines) = &self.details {
                let body = lines
                    .iter()
                    .flat_map(|line| {
                        line.as_bytes()
                            .chunks(cols.saturating_sub(1).max(1))
                            .map(|s| String::from_utf8_lossy(s).into_owned())
                    })
                    .collect::<Vec<_>>();
                max = body.len().saturating_sub(rows);
                self.offset = self.offset.min(max);
                (
                    body.into_iter()
                        .skip(self.offset)
                        .take(rows)
                        .collect::<Vec<_>>(),
                    format!(
                        "Esc edit   j/k scroll   q quit    {}/{}",
                        self.offset + 1,
                        max + 1
                    ),
                )
            } else {
                let mut roster = self.roster();
                let slots = rows.saturating_sub(5).max(1);
                let begin = (self.cursor + 1).saturating_sub(slots);
                let devices = roster.split_off(4);
                roster.extend(devices.into_iter().skip(begin).take(slots));
                let note = if !self.message.is_empty() {
                    self.message.to_string()
                } else if self.selected.is_empty() {
                    "No devices selected.".into()
                } else if let Ok(p) = self.draft.review(&self.selected) {
                    format!(
                        "{} shards   {} NCU estimate   0 posted",
                        p.quote.shards, p.quote.estimated_ncu
                    )
                } else {
                    "Cannot preview this selection.".into()
                };
                roster.push(note);
                (
                    roster,
                    "Space toggle   1 only   x clear   Enter review   q quit".into(),
                )
            };
            frame.resize(rows, String::new());
            frame.push(hint);
            if frame != last {
                screen.draw(&frame, cols)?;
                last = frame;
            }
            let key = loop {
                if let Some(key) = screen.key(Duration::from_millis(200))? {
                    break key;
                }
            };
            match key {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Null => last.clear(),
                KeyCode::Esc if self.details.is_some() => self.details = None,
                KeyCode::Esc => return Ok(()),
                _ if self.details.is_none() => self.choose(key),
                KeyCode::Char('j') | KeyCode::Down => self.offset = self.offset.saturating_add(1),
                KeyCode::Char('k') | KeyCode::Up => self.offset = self.offset.saturating_sub(1),
                KeyCode::PageDown => self.offset = self.offset.saturating_add(rows),
                KeyCode::PageUp => self.offset = self.offset.saturating_sub(rows),
                KeyCode::Home => self.offset = 0,
                KeyCode::End => self.offset = max,
                _ => {}
            }
        }
    }
}

pub fn run(template: &Path, inventory: &Path, selected: &[String], once: bool) -> ExitCode {
    let Some(picker) = Picker::load(template, inventory, selected) else {
        eprintln!("hearth tui: check the private inventory, local template and exact device IDs");
        return ExitCode::from(2);
    };
    if once {
        let lines = if selected.is_empty() {
            picker.roster()
        } else {
            let Ok(p) = picker.draft.review(selected) else {
                return ExitCode::from(2);
            };
            review(&p)
        };
        if crate::remote::print(&(lines.join("\n") + "\n")).is_ok() {
            return ExitCode::SUCCESS;
        }
    } else if picker.interactive().is_ok() {
        return ExitCode::SUCCESS;
    }
    eprintln!("hearth tui: terminal unavailable. Try --once");
    ExitCode::FAILURE
}
