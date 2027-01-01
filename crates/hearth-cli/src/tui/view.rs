use hearth_client::api::JobStatus;
use hearth_core::EscrowStatus;

use super::state::{Data, Link, Page, Supply, View, needs_report, tracking};

pub fn banner(data: &Data, demo: bool) -> Vec<String> {
    header(data, demo, data.inventory.as_ref().and_then(|v| v.notice()))
}

fn header(data: &Data, demo: bool, notice: Option<String>) -> Vec<String> {
    let link = match data.link {
        Link::Setup if data.local.as_ref().is_some_and(|s| s.only) => "local",
        Link::Setup => "setup",
        Link::Online if demo => "sample data",
        Link::Online => "online",
        Link::Offline => "OFFLINE / stale",
        Link::Denied => "access denied",
        Link::Invalid => "invalid response",
    };
    let supply = if demo {
        match data.supply {
            Supply::Off => "managed worker off",
            Supply::Running => "managed worker ON",
            Supply::Stopping => "managed worker STOPPING",
        }
    } else {
        "managed intake OFF"
    };
    let mode = if demo { "DEMO" } else { "LIVE" };
    let time = data
        .observed
        .map(|t| t.format("%F %T UTC").to_string())
        .unwrap_or_else(|| "no observation".into());
    let counts = if data.observed.is_some() {
        let active = data.jobs.iter().filter(|j| tracking(j)).count();
        let due = data.jobs.iter().filter(|j| needs_report(j)).count();
        let suffix = if data.incomplete_inbox { "+" } else { "" };
        format!(
            "{active} active   {}{suffix} drafts   {due} due",
            data.proposals.len()
        )
    } else {
        String::new()
    };
    let mut lines = vec![format!("hearth   {mode}   /   {link}   /   {supply}")];
    if let Some(observed) = data.observed {
        let age = if data.link == Link::Offline {
            format!(
                "   {}s ago",
                (chrono::Utc::now() - observed).num_seconds().max(0)
            )
        } else {
            String::new()
        };
        lines.push(format!("As of {time}{age}    {counts}"));
    } else {
        lines.push("No observation yet".into());
    }
    lines.extend(notice);
    lines
}

pub fn lines(data: &Data, view: &View, demo: bool) -> Vec<String> {
    let mut out = banner(data, demo);
    out.push(format!("> {}", view.reason));
    out.push(String::new());
    out.extend(body(data, view, demo));
    out
}

pub(super) fn body(data: &Data, view: &View, demo: bool) -> Vec<String> {
    let mut out = Vec::new();
    if view.page == Page::Missing {
        out.push("Check the ID and your access.".into());
        return out;
    }
    if data.link == Link::Offline
        && data.observed.is_none()
        && matches!(view.page, Page::Jobs | Page::Review | Page::Results)
    {
        out.push("Observation unavailable. Reconnect to check current work.".into());
        return out;
    }
    if !demo && view.page == Page::Mac && (data.local.is_some() || data.inventory.is_some()) {
        if view.detail.is_none()
            && let Some(services) = &data.local
        {
            services.panel(&mut out);
        }
        if let Some(items) = &data.inventory {
            items.panel(&mut out, view.detail.as_deref());
        }
        out.iter_mut().for_each(|line| line.retain(visible));
        return out;
    }
    match data.link {
        Link::Setup if data.local.as_ref().is_some_and(|s| s.only) => {
            out.push("Local view. Press 4 for services or q to leave.".into())
        }
        Link::Setup => out.extend([
            "First run    Join a Guild".into(),
            "No member key found at the selected path.".into(),
            String::new(),
            "Already a member? Use your existing identity.".into(),
            "  hearth tui --profile NAME".into(),
            "  hearth tui --broker URL --identity FILE".into(),
            String::new(),
            "New member".into(),
            "  1  Check domain, broker URL, key and partners with the operator.".into(),
            "  2  Keep one local identity. New key? See hearth keygen --help".into(),
            "  3  Signed application    hearth join plan --help  then sign".into(),
            "     Manual enrollment    Send only the public key.".into(),
            "  4  Check the decision with hearth join verify and sign in.".into(),
            "Operator invitation? Inspect evidence with hearth tui --invitation FILE".into(),
            String::new(),
            "Joining does not enroll a device or offer compute.".into(),
            "Experiment artifacts must be published under an open license.".into(),
            "Explore sample data with hearth tui --demo".into(),
        ]),
        Link::Denied if !demo => out.extend([
            "Cannot confirm membership.".into(),
            "Check the identity file, its permissions and the broker URL.".into(),
            "Ask the operator to verify your membership before replacing a key.".into(),
        ]),
        Link::Denied => out.push("Check your key, membership and broker.".into()),
        Link::Invalid => out.push("Cannot verify the broker response.".into()),
        _ => match view.page {
            Page::Network => {
                out.push("01  Network".into());
                if demo {
                    if let Some(m) = &data.member {
                        out.push(format!("{}  --->  home Guild", m.member_id));
                    }
                    super::demo::network(&mut out);
                } else if data.link == Link::Offline {
                    out.push("Check the broker URL and your connection.".into());
                } else {
                    network(&mut out, data);
                }
            }
            Page::Jobs | Page::Results => {
                let results = view.page == Page::Results;
                out.push(
                    if results {
                        "05  Results + ledger"
                    } else {
                        "02  Experiments"
                    }
                    .into(),
                );
                if results && let Some(m) = &data.member {
                    out.push(format!(
                        "Balance {:.2} NCU    Reserved {:.2} NCU    Open cases {}",
                        m.balance_ncu, m.reserved_ncu, m.open_cases
                    ));
                }
                if let Some(id) = &view.detail {
                    if let Some(j) = data.job(id) {
                        details(&mut out, j);
                        if demo {
                            super::demo::job(&mut out, j);
                        } else {
                            if let Some(who) = &data.scope {
                                out.push(format!("Home Guild   {}", who.guild_domain));
                            }
                            out.push("Writer and machine are unknown.".into());
                        }
                    } else {
                        out.push("Target unavailable".into());
                    }
                } else if data.jobs.is_empty() {
                    out.push("No experiments to show.".into());
                } else {
                    for job in data.rows(view.page) {
                        let state = if results && needs_report(job) {
                            "DUE"
                        } else {
                            crate::remote::state(job)
                        };
                        out.push(format!(
                            "{}   {}/{}   {state}   {}",
                            job.job_id, job.shards.verified, job.shards.total, job.name
                        ));
                    }
                }
            }
            Page::Review => {
                out.push("03  Review".into());
                if data.incomplete_inbox && view.detail.is_none() {
                    out.push(
                        "Partial inbox. Use hearth tui --review ID to open a specific draft."
                            .into(),
                    );
                }
                if let Some(id) = view.detail.as_deref()
                    && !data.proposals.iter().any(|d| d == id)
                {
                    out.push("Draft unavailable or expired.".into());
                } else if data.proposals.is_empty() && !data.incomplete_inbox {
                    out.push("No drafts awaiting review.".into());
                }
                for id in &data.proposals {
                    if view.detail.as_ref().is_none_or(|d| d == id) {
                        let label = if data.review(id).is_some_and(|r| r.checking) {
                            "checking submission"
                        } else {
                            "awaiting review    unsent"
                        };
                        out.push(format!("Draft {id}    {label}"));
                        if view.detail.is_some()
                            && let Some(review) = data.review(id)
                        {
                            out.extend(review.lines());
                        }
                    }
                }
            }
            Page::Mac => {
                out.push("04  This Mac".into());
                if !demo {
                    out.extend([
                        String::new(),
                        "Offering off   /   No compute worker managed by this terminal.".into(),
                        "Independently started workers are not monitored or controlled here."
                            .into(),
                        String::new(),
                        "To rehearse offering and stopping one slot, run".into(),
                        "  hearth tui --demo worker".into(),
                    ]);
                }
            }
            Page::Missing => (),
        },
    }
    out.iter_mut().for_each(|line| line.retain(visible));
    out
}

fn network(out: &mut Vec<String>, data: &Data) {
    let (Some(you), Some(m)) = (&data.scope, &data.member) else {
        return;
    };
    let work = data.rows(Page::Network);
    let count = |get: fn(&JobStatus) -> u32| work.iter().map(|j| u64::from(get(j))).sum::<u64>();
    let total = count(|j| j.shards.total);
    let verified = count(|j| j.shards.verified);
    let open = count(|j| j.shards.open);
    let failed = count(|j| j.shards.failed);
    let access = if m.suspended {
        "suspended"
    } else {
        "connected"
    };
    out.extend([
        format!("  You       {}   ({access})", you.handle),
        format!("   +-- Home Guild   {}", you.guild_domain),
        "       |".into(),
        format!(
            "       +-- Your experiments   {} jobs   /   {total} shards",
            work.len()
        ),
        format!("       |      Open {open}     Verified {verified}     Failed {failed}"),
        "       +-- Writers and free slots   Unknown to this client".into(),
        String::new(),
    ]);
    if work.is_empty() {
        out.push("No experiments yet. Press 3 to inspect a proposed job.".into());
        return;
    }
    out.push("  Your jobs    /    j/k select   Enter progress   5 results".into());
    for job in work {
        let done = u64::from(job.shards.verified) * 10 / u64::from(job.shards.total);
        let bar = format!(
            "{}{}",
            "#".repeat(done as usize),
            ".".repeat(10 - done as usize)
        );
        out.push(format!(
            "{}   [{bar}]  {} verified of {}",
            job.job_id, job.shards.verified, job.shards.total
        ));
    }
}

pub(super) fn visible(c: char) -> bool {
    !c.is_control()
        && !matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}

fn details(out: &mut Vec<String>, job: &JobStatus) {
    let c = &job.shards;
    let progress = u64::from(c.verified) * 100 / u64::from(c.total);
    let filled = progress as usize / 5;
    let bar = format!("{}{}", "#".repeat(filled), ".".repeat(20 - filled));
    out.push(format!("{}    {}", job.job_id, crate::remote::state(job)));
    out.push(job.name.clone());
    out.push(format!(
        "[{bar}]  {progress}%  Verified {}/{}    Audited {}",
        c.verified, c.total, c.audited
    ));
    out.push(format!(
        "Open {}   Failed {}   Doubtful {}   Abandoned attempts {}",
        c.open, c.failed, c.doubtful, job.given_up
    ));
    let escrow = &job.escrow;
    let state = match escrow.status {
        EscrowStatus::Settled => "publication confirmed",
        EscrowStatus::Released => "released",
        EscrowStatus::Forfeited => "forfeited",
        EscrowStatus::Locked if needs_report(job) => "publication report due",
        EscrowStatus::Locked if escrow.problem.is_some() => "unconfirmed, broker will recheck",
        EscrowStatus::Locked if escrow.claim.is_some() => "reported, awaiting verification",
        EscrowStatus::Locked if job.closed_at.is_some() && c.verified > 0 => "awaiting assembly",
        EscrowStatus::Locked => "locked",
    };
    out.push(format!("Escrow   {:.2} NCU   {state}", escrow.locked_ncu));
    if let Some(deadline) = escrow.deadline {
        out.push(format!("Deadline   {} UTC", deadline.format("%F %T")));
    }
    if let Some(digest) = &job.artifact_sha256 {
        out.push(format!("SHA256  {digest}"));
        out.push(format!("Target  {}", escrow.publish_target));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_stop_preserves_the_age_of_cached_observations() {
        let mut data = Data::empty(Link::Offline);
        let notice = || Some("Stop pending   delivery unconfirmed".to_string());
        let waiting = header(&data, false, notice());
        assert!(waiting[0].contains("OFFLINE"));
        assert_eq!(waiting[1], "No observation yet");
        assert!(waiting[2].contains("Stop pending"));
        let now = chrono::Utc::now() - chrono::Duration::seconds(90);
        data.observed = Some(now);
        let cached = header(&data, false, notice());
        assert!(cached[0].contains("OFFLINE"));
        assert!(cached[1].starts_with(&format!("As of {}", now.format("%F %T UTC"))));
        assert!(cached[1].contains("s ago"));
        assert!(cached[2].contains("Stop pending"));
        assert_eq!(banner(&data, false).len(), 2);
    }
}
