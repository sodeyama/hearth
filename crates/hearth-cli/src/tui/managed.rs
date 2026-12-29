use super::terminal::Screen;
use crate::{machine::Failure, managed::read};
use crossterm::event::KeyCode;
use hearth_cli::setup::owner::Route;
use hearth_client::managed::view::{Inspect, PAGE, Page, Readout};
use std::{
    io,
    process::ExitCode,
    sync::mpsc,
    time::{Duration, Instant},
};

fn observe(route: &Route, job: &str, from: u32) -> Result<(i64, Page), Failure> {
    let r = read::current(
        route,
        Inspect::Status {
            job: job.into(),
            from,
        },
    )?;
    let Readout::Status { page } = r.data else {
        return Err(Failure::InvalidResponse);
    };
    Ok((r.observed_at_ms, page))
}

fn interactive(route: Route, job: String, mut from: u32) -> io::Result<()> {
    let screen = Screen::enter()?;
    let (commands, queries) = mpsc::sync_channel(1);
    let (events, replies) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        while let Ok(first) = queries.recv() {
            let result = observe(&route, &job, first);
            if events.send((first, result)).is_err() {
                break;
            }
        }
    });
    let mut pending = false;
    let mut next_read = Instant::now();
    let mut failed = false;
    let mut last_seen = 0;
    let mut active = None;
    let mut previous = Vec::new();
    let mut offset = 0usize;
    let mut failures = 0u32;
    loop {
        if !pending && Instant::now() >= next_read {
            commands
                .send(from)
                .map_err(|_| io::Error::other("reader unavailable"))?;
            pending = true;
        }
        match replies.try_recv() {
            Ok((first, result)) => {
                pending = false;
                if from != first {
                    continue;
                }
                match result {
                    Ok((at, page)) if at >= last_seen => {
                        failures = 0;
                        last_seen = at;
                        failed = false;
                        active = Some((at, page));
                        next_read = Instant::now() + Duration::from_secs(3);
                    }
                    _ => {
                        failures = (failures + 1).min(4);
                        failed = true;
                        active = None;
                        next_read = Instant::now() + Duration::from_secs(1 << failures);
                    }
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(io::Error::other("reader unavailable"));
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let (width, height) = crossterm::terminal::size()?;
        let cols = usize::from(width.min(500));
        let rows = usize::from(height.min(250).saturating_sub(1));
        let lines = if let Some((time, page)) = &active {
            read::lines(page, *time)
        } else if failed {
            vec![
                "hearth   /   OFFLINE   /   Private status unavailable".into(),
                "Previous data cleared. Check the profile, job and controller.".into(),
            ]
        } else {
            vec!["hearth   /   Private experiment   /   Reading controller...".into()]
        };
        let mut body = Vec::new();
        for line in lines {
            if line.is_empty() {
                body.push(line);
            } else {
                body.extend(
                    line.as_bytes()
                        .chunks(cols.saturating_sub(1).max(1))
                        .map(|b| String::from_utf8_lossy(b).into_owned()),
                );
            }
        }
        let max = body.len().saturating_sub(rows);
        offset = offset.min(max);
        let mut frame = body.into_iter().skip(offset).take(rows).collect::<Vec<_>>();
        frame.resize(rows, String::new());
        frame.push(format!(
            "q quit   j/k scroll   [ ] shards   read only   {}/{}",
            offset + 1,
            max + 1
        ));
        if frame != previous {
            screen.draw(&frame, cols)?;
            previous = frame;
        }
        let Some(key) = screen.key(Duration::from_millis(125))? else {
            continue;
        };
        match key {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
            KeyCode::Null => previous.clear(),
            KeyCode::Char('j') | KeyCode::Down => offset = offset.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => offset = offset.saturating_sub(1),
            KeyCode::Home => offset = 0,
            KeyCode::End => offset = max,
            KeyCode::PageDown => offset = offset.saturating_add(rows),
            KeyCode::PageUp => offset = offset.saturating_sub(rows),
            KeyCode::Char('[' | ']') => {
                let next = if key == KeyCode::Char('[') {
                    Some(from.saturating_sub(PAGE))
                } else {
                    active.as_ref().and_then(|(_, p)| p.next())
                };
                if let Some(next) = next
                    && next != from
                {
                    from = next;
                    active = None;
                    offset = 0;
                    failed = false;
                    next_read = Instant::now();
                }
            }
            _ => {}
        }
    }
}

pub fn run(profile: &str, job: &str, from: u32, once: bool) -> ExitCode {
    if !hearth_core::names::is_lower_hex(job, 32) {
        return ExitCode::from(2);
    }
    let Ok(route) = read::route(profile) else {
        eprintln!("hearth tui: owner profile unavailable");
        return ExitCode::from(3);
    };
    if once {
        let Ok((at, page)) = observe(&route, job, from) else {
            eprintln!("hearth tui: private job unavailable");
            return ExitCode::from(3);
        };
        if crate::remote::print(&(read::lines(&page, at).join("\n") + "\n")).is_ok() {
            return ExitCode::SUCCESS;
        }
    } else if interactive(route, job.into(), from).is_ok() {
        return ExitCode::SUCCESS;
    }
    eprintln!("hearth tui: terminal unavailable. Try --once");
    ExitCode::FAILURE
}
