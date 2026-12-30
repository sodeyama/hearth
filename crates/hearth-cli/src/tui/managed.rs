use super::terminal::Screen;
use crate::{
    machine::Failure,
    managed::{read, stop},
};
use crossterm::event::KeyCode;
use hearth_cli::setup::owner::Route;
use hearth_client::managed::{
    Counts,
    view::{Inspect, PAGE, Readout},
};
use std::{
    io,
    process::ExitCode,
    sync::mpsc,
    time::{Duration, Instant},
};

pub(super) enum Subject {
    Job(String),
    Stop(String),
}

struct Frame {
    lines: Vec<String>,
    next: Option<u32>,
    stop: Option<Progress>,
    placement: Option<Vec<String>>,
}

#[derive(Clone, Copy)]
struct Progress {
    revision: u32,
    counts: Counts,
}

impl Progress {
    fn follows(self, last: Self) -> bool {
        let (c, b) = (self.counts, last.counts);
        self.revision == last.revision
            && c.consistent()
            && b.consistent()
            && c.total == b.total
            && c.intake_closed >= b.intake_closed
            && c.idle >= b.idle
            && c.execution_confirmed - c.idle >= b.execution_confirmed - b.idle
            && c.handback_confirmed >= b.handback_confirmed
    }
}

impl Subject {
    fn id(&self) -> &str {
        match self {
            Self::Job(id) | Self::Stop(id) => id,
        }
    }
}

fn observe(route: &Route, subject: &Subject, from: u32) -> Result<(i64, Frame), Failure> {
    match subject {
        Subject::Stop(id) => {
            let v = stop::current(route, id)?;
            let seen = Progress {
                revision: v.revision,
                counts: v.counts,
            };
            Ok((
                v.at,
                Frame {
                    lines: v.lines(),
                    next: None,
                    placement: None,
                    stop: Some(seen),
                },
            ))
        }
        Subject::Job(job) => {
            let r = read::current(
                route,
                Inspect::Status {
                    job: job.clone(),
                    from,
                },
            )?;
            let Readout::Status { page } = r.data else {
                return Err(Failure::InvalidResponse);
            };
            let at = r.observed_at_ms;
            Ok((
                at,
                Frame {
                    lines: read::lines(&page, at),
                    next: page.next(),
                    placement: Some(read::placement(&page, at)),
                    stop: None,
                },
            ))
        }
    }
}

impl Frame {
    fn view(&self, by_device: bool) -> &[String] {
        if by_device && let Some(lines) = self.placement.as_deref() {
            return lines;
        }
        &self.lines
    }
}

fn interactive(
    route: Route,
    subject: Subject,
    mut from: u32,
    mut by_device: bool,
) -> io::Result<()> {
    let tracking = matches!(subject, Subject::Stop(_));
    let screen = Screen::enter()?;
    let (commands, queries) = mpsc::sync_channel(1);
    let (events, replies) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        while let Ok(first) = queries.recv() {
            let result = observe(&route, &subject, first);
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
    let mut progress = None;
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
                    Ok((at, page))
                        if at >= last_seen
                            && page
                                .stop
                                .zip(progress)
                                .is_none_or(|(new, old)| new.follows(old)) =>
                    {
                        progress = page.stop;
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
        let lines = if let Some((_, page)) = &active {
            page.view(by_device).to_vec()
        } else if failed {
            vec![
                "hearth   /   OFFLINE   /   Private status unavailable".into(),
                if tracking {
                    "Previous data cleared. Check the profile, request and controller.".into()
                } else {
                    "Previous data cleared. Check the profile, job and controller.".into()
                },
            ]
        } else {
            vec![if tracking {
                "hearth   /   Stop progress   /   Reading controller...".into()
            } else {
                "hearth   /   Private experiment   /   Reading controller...".into()
            }]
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
        let pages = if tracking {
            ""
        } else if by_device {
            "d shards  [ ] pages  "
        } else {
            "d devices  [ ] pages  "
        };
        frame.push(format!(
            "q quit   j/k scroll   {pages}read only   {}/{}",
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
            KeyCode::Char('d') if !tracking => {
                offset = 0;
                by_device = !by_device;
            }
            KeyCode::Char('j') | KeyCode::Down => offset = offset.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => offset = offset.saturating_sub(1),
            KeyCode::Home => offset = 0,
            KeyCode::End => offset = max,
            KeyCode::PageDown => offset = offset.saturating_add(rows),
            KeyCode::PageUp => offset = offset.saturating_sub(rows),
            KeyCode::Char('[' | ']') if !tracking => {
                let next = if key == KeyCode::Char('[') {
                    Some(from.saturating_sub(PAGE))
                } else {
                    active.as_ref().and_then(|(_, p)| p.next)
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

pub(super) fn run(
    profile: &str,
    subject: Subject,
    from: u32,
    once: bool,
    by_device: bool,
) -> ExitCode {
    if !hearth_core::names::is_lower_hex(subject.id(), 32) {
        return ExitCode::from(2);
    }
    let Ok(route) = read::route(profile) else {
        eprintln!("hearth tui: owner profile unavailable");
        return ExitCode::from(3);
    };
    if once {
        let Ok((_, page)) = observe(&route, &subject, from) else {
            match subject {
                Subject::Job(_) => eprintln!("hearth tui: private job unavailable"),
                Subject::Stop(_) => eprintln!("hearth tui: stop progress unavailable"),
            }
            return ExitCode::from(3);
        };
        if crate::remote::print(&(page.view(by_device).join("\n") + "\n")).is_ok() {
            return ExitCode::SUCCESS;
        }
    } else if interactive(route, subject, from, by_device).is_ok() {
        return ExitCode::SUCCESS;
    }
    eprintln!("hearth tui: terminal unavailable. Try --once");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_cannot_replace_a_confirmed_exit_or_change_the_original_set() {
        let base = Progress {
            revision: 4,
            counts: Counts {
                total: 2,
                intake_closed: 2,
                execution_confirmed: 1,
                exit_unconfirmed: 1,
                interruption_pending: 0,
                handback_confirmed: 0,
                idle: 0,
            },
        };
        let mut next = base;
        next.counts.handback_confirmed = 1;
        assert!(next.follows(base));
        assert!(!base.follows(next));
        next.revision += 1;
        assert!(!next.follows(base));
        next = base;
        next.counts.idle = 1;
        assert!(!next.follows(base));
        next.counts.total = 3;
        assert!(!next.follows(base));
    }
}
