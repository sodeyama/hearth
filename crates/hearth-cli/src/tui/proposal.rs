use super::terminal::Screen;
use super::*;
use crossterm::event::KeyCode;
use hearth_cli::setup::owner::{Route, proposal::Proposal};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Pending,
    Expired,
    Rejected,
    TrialRecorded,
    TrialAdmitted,
    TrialRefused,
}

impl State {
    fn heading(self) -> &'static str {
        match self {
            Self::Pending => "Owner review pending",
            Self::Expired => "Expired",
            Self::Rejected => "Rejected",
            Self::TrialRecorded => "Trial awaiting receipt",
            Self::TrialAdmitted => "Trial admitted",
            Self::TrialRefused => "Trial refused",
        }
    }
}

struct Review {
    route: Route,
    proposal: Proposal,
    terms: Vec<String>,
    previous: bool,
}

impl Review {
    fn load(profile: &str, inbox: &Path, id: &str) -> Result<Self, Failure> {
        let route = crate::managed::read::route(profile)?;
        let proposal = crate::managed::proposal::original(&route, inbox, id)?;
        let p = match proposal.inspect(&route, inbox, id) {
            Ok(p) => p,
            Err(_) => {
                let previous = Self {
                    route,
                    proposal,
                    terms: vec![
                        format!("Proposal   {id}"),
                        "Earlier profile. Status only.".into(),
                    ],
                    previous: true,
                };
                previous.state(inbox)?;
                return Ok(previous);
            }
        };
        if crate::managed::read::route(profile)? != route {
            return Err(Failure::Unavailable);
        }
        let mut terms = crate::managed::review(&p);
        terms.drain(..2);
        let slots = p.quote.shards.min(p.selected.len() as u32);
        terms.splice(
            0..0,
            [
                format!("Proposal   {}", proposal.id()),
                format!(
                    "Review by  {}",
                    crate::managed::read::timestamp(proposal.expires() * 1000)
                ),
                format!("Minimum 1 slot, up to {slots}. Run time unknown."),
                "Local owner seal checked.".into(),
                "Each provider must separately consent on its device.".into(),
                "Sharing, availability and host enforcement unconfirmed.".into(),
            ],
        );
        Ok(Self {
            route,
            proposal,
            terms,
            previous: false,
        })
    }

    fn current(&self, inbox: &Path) -> Result<(), Failure> {
        let original = if self.previous {
            crate::managed::proposal::original(&self.route, inbox, self.proposal.id())?
        } else {
            crate::managed::proposal::inspect(&self.route, inbox, self.proposal.id())?.0
        };
        if original != self.proposal {
            return Err(Failure::Unavailable);
        }
        Ok(())
    }

    fn state(&self, inbox: &Path) -> Result<State, Failure> {
        use hearth_cli::setup::owner::proposal::ReviewState;
        let decision = if self.previous {
            hearth_cli::setup::owner::proposal::trial::Tracked {
                route: &self.route,
                draft: self.proposal.id(),
            }
            .previous_state(&self.proposal, inbox)
        } else {
            self.proposal.state(&self.route, inbox)
        }
        .map_err(|_| Failure::Unavailable)?;
        Ok(match decision {
            ReviewState::Rejected => State::Rejected,
            ReviewState::Expired => State::Expired,
            ReviewState::Pending => State::Pending,
            ReviewState::TrialRecorded => State::TrialRecorded,
            ReviewState::TrialAdmitted => State::TrialAdmitted,
            ReviewState::TrialRefused => State::TrialRefused,
        })
    }

    fn reject(&self, inbox: &Path) -> Result<(), Failure> {
        if self.previous {
            return Err(Failure::Unavailable);
        }
        self.current(inbox)?;
        self.proposal
            .decline(&self.route, inbox)
            .map_err(|_| Failure::Unavailable)
    }

    fn lines(&self, state: State) -> Vec<String> {
        let mut v = vec![
            format!("hearth   /   My experiments   /   {}", state.heading()),
            match state {
                State::TrialRecorded => {
                    "Look up the original request. Do not resend. No live submission."
                }
                State::TrialAdmitted => "Isolated queue only. No model launch or charge.",
                State::TrialRefused => "Final decision. New work needs a new draft. No charge.",
                _ => "Submission disabled. No reservation or charge. No job or order signature.",
            }
            .into(),
        ];
        v.extend(self.terms.iter().cloned());
        v
    }
}

fn frame(
    lines: &[String],
    width: usize,
    height: usize,
    offset: &mut usize,
    hint: &str,
) -> Vec<String> {
    let width = width.clamp(1, 500);
    let capacity = height.clamp(2, 250) - 1;
    let mut rows = Vec::new();
    for line in lines {
        let chars: Vec<_> = line.chars().collect();
        for part in chars.chunks(width) {
            rows.push(part.iter().collect::<String>());
        }
    }
    *offset = (*offset).min(rows.len().saturating_sub(capacity));
    let mut result: Vec<_> = rows.into_iter().skip(*offset).take(capacity).collect();
    result.resize(capacity, String::new());
    result.push(hint.to_owned());
    result
}

fn run_interactive(owner: &Review, inbox: &Path) -> Result<(), Failure> {
    let screen = Screen::enter().map_err(|_| Failure::Input)?;
    let mut last = Vec::new();
    let mut offset = 0;
    let mut confirm = false;
    let mut check = Instant::now();
    let mut previous = None;
    loop {
        let check_deadline =
            previous == Some(State::Pending) && !owner.proposal.pending_at(Utc::now().timestamp());
        let status = if let Some(last) = previous
            && Instant::now() < check
            && !check_deadline
        {
            last
        } else {
            owner.current(inbox)?;
            check = Instant::now() + Duration::from_secs(2);
            owner.state(inbox)?
        };
        if previous != Some(status) {
            offset = 0;
            confirm = false;
            previous = Some(status);
            last.clear();
        }
        let hint = match (status, confirm) {
            (State::Pending, true) => "Y reject · Esc cancel",
            (State::Pending, false) => "R reject · j/k scroll · q quit",
            _ => "j/k scroll · q quit",
        };
        let (width, height) = crossterm::terminal::size().map_err(|_| Failure::Unavailable)?;
        let rows = frame(
            &owner.lines(status),
            width.saturating_sub(1).into(),
            height.into(),
            &mut offset,
            hint,
        );
        if rows != last {
            screen
                .draw(&rows, width.into())
                .map_err(|_| Failure::Unavailable)?;
            last = rows;
        }
        let Some(code) = screen
            .key(Duration::from_millis(250))
            .map_err(|_| Failure::Unavailable)?
        else {
            continue;
        };
        match code {
            KeyCode::Char('q') => return Ok(()),
            KeyCode::Esc if !confirm => return Ok(()),
            KeyCode::Null => {
                last.clear();
                confirm = false;
            }
            KeyCode::Char('Y') if confirm => {
                owner.reject(inbox)?;
                check = Instant::now();
                confirm = false;
                offset = 0;
            }
            _ if confirm => confirm = false,
            KeyCode::Char('R') if status == State::Pending => {
                owner.current(inbox)?;
                confirm = true;
            }
            KeyCode::Char('j') | KeyCode::Down => offset = offset.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => offset = offset.saturating_sub(1),
            KeyCode::PageDown => {
                offset = offset.saturating_add(usize::from(height.saturating_sub(1)))
            }
            KeyCode::PageUp => {
                offset = offset.saturating_sub(usize::from(height.saturating_sub(1)))
            }
            KeyCode::Home => offset = 0,
            KeyCode::End => offset = usize::MAX,
            _ => (),
        }
    }
}

fn show(profile: &str, inbox: &Path, id: &str, once: bool) -> Result<(), Failure> {
    let owner = Review::load(profile, inbox, id)?;
    if !once {
        return run_interactive(&owner, inbox);
    }
    let state = owner.state(inbox)?;
    crate::remote::print(&(owner.lines(state).join("\n") + "\n")).map_err(|_| Failure::Unavailable)
}

pub(super) fn run(profile: &str, inbox: &Path, id: &str, once: bool) -> ExitCode {
    match show(
        profile,
        &crate::managed::proposal::directory(inbox),
        id,
        once,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!(
                "hearth tui: proposal unavailable. Check the original profile, inbox and draft ID."
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_to_the_complete_fingerprint_in_a_narrow_window() {
        let mut offset = usize::MAX;
        let rows = frame(&["123456789abcdefghi".to_owned()], 5, 3, &mut offset, "end");
        assert_eq!(rows, ["bcdef", "ghi", "end"]);
        assert_eq!(offset, 2);
    }
}
