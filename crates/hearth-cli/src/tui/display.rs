use super::terminal::Screen;
use chrono::Utc;
use crossterm::event::KeyCode;
use hearth_cli::setup::display;
use hearth_client::display::{Observation, Phase};
use std::{
    io,
    process::ExitCode,
    sync::mpsc,
    time::{Duration, Instant},
};

const MAX_AGE: Duration = Duration::from_secs(6);

fn frame(v: Option<&Observation>, now: i64) -> Vec<String> {
    let mut out = vec![
        "hearth   /   READ ONLY   /   Single experiment".into(),
        String::new(),
    ];
    if let Some(v) = v.filter(|v| v.expires > now && v.at.abs_diff(now) <= 10) {
        out.push(format!("  {}", v.alias));
        if let Some(phase) = v.phase {
            let state = match phase {
                Phase::Open => "open",
                Phase::Closed => "closed",
                Phase::Cancelled => "cancelled",
            };
            out.push(format!("  Experiment  {state}"))
        }
        if let Some(c) = v.counts {
            let len = 32;
            let filled = (u64::from(c.verified) * len as u64 / u64::from(c.total.max(1))) as usize;
            out.push(format!(
                "  [{}{}]   {} / {} verified",
                "#".repeat(filled),
                "-".repeat(len - filled),
                c.verified,
                c.total
            ));
            out.push(format!(
                "  {} open    {} audited    {} failed",
                c.open, c.audited, c.failed
            ));
        }
        out.push(String::new());
        out.push(format!(
            "  Access expires in {}s",
            v.expires.saturating_sub(now)
        ));
    } else {
        out.push("  No verified update. Check access or connectivity.".into())
    }
    out.push(String::new());
    out.push("  q quit".into());
    out
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn live(name: String, id: String) -> io::Result<()> {
    let terminal = Screen::enter()?;
    let (tx, rx) = mpsc::sync_channel(1);
    thread(name, id, tx)?;
    let mut latest: Option<(Instant, Observation)> = None;
    let mut previous = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(data) => latest = data,
            Err(mpsc::TryRecvError::Disconnected) => latest = None,
            Err(mpsc::TryRecvError::Empty) => (),
        }
        let (w, h) = crossterm::terminal::size()?;
        let current = latest
            .as_ref()
            .filter(|(received, _)| received.elapsed() < MAX_AGE)
            .map(|(_, v)| v);
        let mut lines = frame(current, Utc::now().timestamp());
        let footer = lines.pop().unwrap_or_default();
        lines.resize(usize::from(h.min(250).saturating_sub(1)), String::new());
        lines.push(footer);
        if previous != lines {
            terminal.draw(&lines, usize::from(w.min(500)))?;
            previous = lines;
        }
        match terminal.key(Duration::from_millis(100))? {
            Some(KeyCode::Char('q')) => return Ok(()),
            Some(KeyCode::Null) => previous.clear(),
            _ => (),
        }
    }
}

fn thread(
    name: String,
    id: String,
    tx: mpsc::SyncSender<Option<(Instant, Observation)>>,
) -> io::Result<()> {
    let rt = runtime()?;
    std::thread::Builder::new()
        .name("read-display".into())
        .spawn(move || {
            loop {
                let value = rt
                    .block_on(display::read(&name, &id))
                    .ok()
                    .map(|v| (Instant::now(), v));
                if tx.send(value).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        })?;
    Ok(())
}

pub fn run(name: &str, id: &str, once: bool) -> ExitCode {
    if !hearth_core::names::is_lower_hex(id, 32) {
        return ExitCode::from(2);
    }
    if once {
        let snapshot = runtime()
            .ok()
            .and_then(|rt| rt.block_on(display::read(name, id)).ok());
        let lines = frame(snapshot.as_ref(), Utc::now().timestamp());
        if crate::remote::print(&(lines.join("\n") + "\n")).is_err() || snapshot.is_none() {
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    match live(name.into(), id.into()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("hearth tui: display unavailable");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hide_an_expired_view_even_if_the_connection_is_stalled() {
        let v = Observation {
            version: 1,
            id: "a".repeat(32),
            alias: "trial".into(),
            fingerprint: "e".repeat(64),
            fields: hearth_client::display::Fields::Phase,
            phase: Some(Phase::Closed),
            counts: None,
            at: 10,
            at_ms: 10_000,
            expires: 12,
        };
        let visible = frame(Some(&v), 11).join(" ");
        assert!(
            visible.contains("trial") && visible.contains("closed") && !visible.contains("audited")
        );
        let hidden = frame(Some(&v), 12).join(" ");
        assert!(!hidden.contains("trial") && !hidden.contains("closed"));
    }
}
