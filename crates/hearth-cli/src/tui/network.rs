use super::terminal::Screen;
use std::path::PathBuf;
mod pick;
use crate::{
    managed::read,
    network::{self, Snapshot},
};
use crossterm::event::KeyCode;
use hearth_cli::setup::owner::Route;
use hearth_client::capacity::{REFRESH_SECS, Selection};
use pick::Pick;
use std::{
    io,
    process::ExitCode,
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Browser {
    pick: Option<Pick>,
    pages: Vec<String>,
    detail: Option<String>,
    selected: Option<String>,
}

impl Browser {
    fn input(&mut self, key: KeyCode, active: Option<&Snapshot>) -> bool {
        if let Some(recheck) = self.choosing(key, active) {
            return recheck;
        }
        key == KeyCode::Char('r') || self.navigate(key, active)
    }
    fn requested(&self) -> Selection {
        if let Some(slot) = &self.detail {
            Selection::Exact { slot: slot.clone() }
        } else {
            Selection::Page {
                after: self.pages.last().cloned(),
            }
        }
    }

    fn navigate(&mut self, key: KeyCode, snap: Option<&Snapshot>) -> bool {
        if self.detail.is_some() {
            if matches!(key, KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('b')) {
                self.detail = None;
                return true;
            }
            return false;
        }
        if key == KeyCode::Char('[') && self.pages.pop().is_some() {
            self.selected = None;
            return true;
        }
        let Some(s) = snap else {
            return false;
        };
        let rows = &s.page.rows;
        let pos = self.position(s);
        match key {
            KeyCode::Char(']') if self.pages.len() < 1024 => {
                if let Some(next) = s.page.next.clone() {
                    self.pages.push(next);
                    self.selected = None;
                    return true;
                }
            }
            KeyCode::Enter => {
                if let Some(row) = rows.get(pos) {
                    self.detail = Some(row.slot.clone());
                    self.selected = self.detail.clone();
                    return true;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(row) = rows.get(pos + 1) {
                    self.selected = Some(row.slot.clone());
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(row) = rows.get(pos.saturating_sub(1)) {
                    self.selected = Some(row.slot.clone());
                }
            }
            _ => {}
        }
        false
    }
    fn position(&self, s: &Snapshot) -> usize {
        s.page
            .rows
            .iter()
            .position(|r| Some(&r.slot) == self.selected.as_ref())
            .unwrap_or(0)
    }
    fn frame(
        &self,
        route: &Route,
        snap: Option<&Snapshot>,
        offline: bool,
        width: usize,
        height: usize,
    ) -> Vec<String> {
        let mut v = vec![format!(
            "hearth   /   Network   /   {}   /   {}",
            route.owner.guild_domain,
            if self.pick.is_some() {
                "unsigned draft"
            } else {
                "read only"
            }
        )];
        if let Some((s, now)) = snap.and_then(|s| s.current().map(|t| (s, t))) {
            let page = &s.page;
            if self.detail.is_some() {
                v.push("Slot details   /   Rechecked directly".into());
                if let Some(r) = page.rows.first() {
                    let t = (r.expires_ms - now + 999) / 1000;
                    v.extend([
                        format!("{}   valid for at most {t}s", r.owner.member),
                        network::offer(r),
                        format!("Slot    {}", r.slot),
                        "Self-reported capacity. No work permission.".into(),
                    ]);
                    for (name, value) in [
                        ("Member", &r.owner.key),
                        ("Issuer", &r.owner.guild.key),
                        ("Runner", &r.disclosure.runtime),
                    ] {
                        for (i, part) in value
                            .as_bytes()
                            .chunks(width.saturating_sub(10).max(1))
                            .enumerate()
                        {
                            let label = if i == 0 { name } else { "" };
                            v.push(format!("{label:<8}{}", String::from_utf8_lossy(part)));
                        }
                    }
                } else {
                    v.push("This slot is no longer visible.".into());
                }
            } else {
                let free = page.rows.iter().filter(|r| r.disclosure.free).count();
                let n = page.rows.len();
                let writers = page
                    .rows
                    .iter()
                    .map(|r| &r.owner.member)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
                v.push(format!(
                    "You --> home Guild --> {writers} writers   {free}/{n} slots free here"
                ));
                v.push(format!(
                    "Page {}   Reported generation capacity   No reservations",
                    self.pages.len() + 1
                ));
                if n == 0 {
                    v.push("No current advertisements shared with you on this page.".into());
                }
                if let Some(p) = &self.pick {
                    v.push(p.hint());
                }
                let visible = height.saturating_sub(v.len() + 1) / 2;
                let pos = self.position(s);
                let offset = pos
                    .saturating_sub(visible / 2)
                    .min(n.saturating_sub(visible));
                for (i, r) in page.rows.iter().enumerate().skip(offset).take(visible) {
                    let marker = if i == pos { ">" } else { " " };
                    let mark = match &self.pick {
                        None => "",
                        Some(p) if p.marked(r) => "[x] ",
                        Some(_) => "[ ] ",
                    };
                    v.push(format!(
                        "{marker} {mark}{}   {}s left",
                        r.owner.member,
                        (r.expires_ms - now + 999) / 1000
                    ));
                    v.push(format!("  {}", network::offer(r)));
                }
            }
        } else if offline {
            v.push("OFFLINE   Capacity unavailable. Previous offers cleared.".into());
        } else {
            v.push("Reading fresh offers from your pinned controller...".into());
        }
        let hint = if self.detail.is_some() {
            "b back   r refresh   q quit"
        } else if self.pick.is_some() {
            "j/k move   Space pick   x clear   W write draft   Enter details   q quit"
        } else {
            "j/k move   Enter details   [ ] pages   r refresh   q quit"
        };
        v.resize(height.saturating_sub(1), String::new());
        v.push(hint.into());
        v
    }
}

fn watch(route: Route, files: Option<(PathBuf, PathBuf)>) -> io::Result<()> {
    let screen = Screen::enter()?;
    let mut browser = Browser {
        pick: files.map(Pick::new),
        ..Browser::default()
    };
    let (send, commands) = mpsc::sync_channel(1);
    let (out, receive) = mpsc::sync_channel(1);
    let source = route.clone();
    std::thread::spawn(move || {
        while let Ok((id, selection)) = commands.recv() {
            if out
                .send((id, network::observe(&source, selection)))
                .is_err()
            {
                break;
            }
        }
    });
    let mut next = Instant::now();
    let mut pending = false;
    let mut offline = false;
    let mut serial = 0_u64;
    let mut active: Option<Snapshot> = None;
    let mut previous = Vec::new();
    let mut latest = 0;
    loop {
        if active.as_ref().is_some_and(|s| s.current().is_none()) {
            active = None;
            next = Instant::now();
        }
        if !pending && next <= Instant::now() {
            send.send((serial, browser.requested()))
                .map_err(|_| io::Error::other("reader unavailable"))?;
            pending = true;
        }
        match receive.try_recv() {
            Ok((id, reply)) => {
                pending = false;
                if id == serial {
                    active = reply
                        .ok()
                        .filter(|s| s.observed >= latest && s.current().is_some());
                    if let Some(s) = &active {
                        latest = s.observed;
                    }
                    if let Some(p) = &mut browser.pick {
                        p.complete(&route, active.as_ref());
                    }
                    offline = active.is_none();
                    next = Instant::now()
                        + Duration::from_secs(if offline { 5 } else { REFRESH_SECS });
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(io::Error::other("reader stopped"));
            }
        }
        let (w, h) = crossterm::terminal::size()?;
        let frame = browser.frame(
            &route,
            active.as_ref(),
            offline,
            usize::from(w.min(500)),
            usize::from(h.min(250)),
        );
        if frame != previous {
            screen.draw(&frame, usize::from(w.min(500)))?;
            previous = frame;
        }
        let Some(key) = screen.key(Duration::from_millis(125))? else {
            continue;
        };
        match key {
            KeyCode::Char('q') => return Ok(()),
            KeyCode::Esc if browser.detail.is_none() => return Ok(()),
            KeyCode::Null => previous.clear(),
            _ if browser.input(key, active.as_ref().filter(|s| s.current().is_some())) => {
                active = None;
                serial = serial.wrapping_add(1);
                offline = false;
                next = Instant::now();
            }
            _ => {}
        }
    }
}

pub fn run(profile: &str, once: bool, files: Option<(PathBuf, PathBuf)>) -> ExitCode {
    let Ok(route) = read::route(profile) else {
        eprintln!("hearth tui: unavailable console profile");
        return ExitCode::from(3);
    };
    if once {
        if let Ok(s) = network::observe(&route, Selection::Page { after: None })
            && crate::remote::print(&(network::lines(&route, &s).join("\n") + "\n")).is_ok()
        {
            return ExitCode::SUCCESS;
        }
    } else if watch(route, files).is_ok() {
        return ExitCode::SUCCESS;
    }
    eprintln!("hearth tui: network view unavailable");
    ExitCode::FAILURE
}
