use crate::{
    machine::{self, Failure},
    managed::read,
};
use chrono::Utc;
use clap::{Args, Subcommand};
use hearth_cli::setup::owner::Route;
use hearth_client::{
    capacity::{Entry, LIFETIME_MS, Page, Selection},
    control::OwnerClient,
};
use serde_json::{Value, json};
use std::{process::ExitCode, time::Instant};

type Output = Result<(Value, Vec<String>), Failure>;

mod advertise;
pub(crate) mod choose;

#[derive(Debug, Args)]
pub struct Options {
    #[arg(
        long,
        help = "Use this console profile and its exact member credential and broker pin."
    )]
    profile: String,
    #[arg(
        long,
        global = true,
        help = "Print one versioned member-only JSON reply. Keep keys and private files away from agents."
    )]
    json: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    #[command(
        about = "Create an unsigned experiment for explicitly selected members. No device selection or work access."
    )]
    Draft(choose::Options),
    #[command(
        about = "Prepare private disclosure to one named member. No advertisement or compute consent."
    )]
    Plan(Box<advertise::Plan>),
    #[command(
        about = "Publish one reviewed observation for at most 45 seconds. Requires the owner key."
    )]
    Share(advertise::Apply),
    #[command(
        about = "Report a newly observed slot state for a live plan, normally every 15 seconds. Never renew cached data."
    )]
    Refresh {
        #[command(flatten)]
        approval: advertise::Apply,
        #[arg(long,value_parser=clap::value_parser!(u32).range(2..4294967295),help="A new increasing sequence, starting at 2.")]
        sequence: u32,
        #[arg(long, value_enum, help = "Freshly observed slot state.")]
        state: advertise::State,
    },
    #[command(about = "Withdraw an advertisement. This leaves any held work alone.")]
    Withdraw(advertise::Apply),
    #[command(
        about = "List only current local offers addressed to this member. A free slot is not a lease."
    )]
    List {
        #[arg(
            long,
            value_name = "SLOT",
            help = "Exclusive cursor returned with the previous page."
        )]
        after: Option<String>,
    },
    #[command(about = "Look up one opaque slot on the same authorized directory.")]
    Show { slot: String },
}

pub(crate) struct Snapshot {
    pub page: Page,
    pub observed: i64,
    started: Instant,
    wall: i64,
}
impl Snapshot {
    pub fn current(&self) -> Option<i64> {
        let ms = i64::try_from(self.started.elapsed().as_nanos().div_ceil(1_000_000)).ok()?;
        let bound = self.wall.checked_add(ms)?;
        let wall = Utc::now().timestamp_millis();
        let now = bound.max(wall);
        if wall < self.wall
            || bound.abs_diff(wall) > 1000
            || ms >= LIFETIME_MS
            || now < self.observed
            || self.page.rows.iter().any(|r| r.expires_ms <= now)
        {
            return None;
        }
        Some(now)
    }
}

fn with_client<T>(
    route: &Route,
    work: impl FnOnce(OwnerClient, &tokio::runtime::Runtime) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::Offline)?;
    let _guard = rt.enter();
    let (before, client) = Route::current(&route.name).ok_or(Failure::Unavailable)?;
    if before != *route {
        return Err(Failure::Unavailable);
    }
    let result = work(client, &rt)?;
    if Route::current(&route.name).is_none_or(|(after, _)| after != *route) {
        return Err(Failure::Unavailable);
    }
    Ok(result)
}

pub(crate) fn observe(route: &Route, selection: Selection) -> Result<Snapshot, Failure> {
    if !selection.valid() {
        return Err(Failure::Input);
    }
    let started = Instant::now();
    let wall = Utc::now().timestamp_millis();
    let reply = with_client(route, |client, rt| {
        rt.block_on(machine::bounded(client.capacity(selection)))
    })?;
    let snap = Snapshot {
        page: reply.page,
        observed: reply.seal.body.observed_ms,
        started,
        wall,
    };
    snap.current().ok_or(Failure::InvalidResponse)?;
    Ok(snap)
}

pub(crate) fn offer(row: &Entry) -> String {
    let d = &row.disclosure;
    let slots = if d.free { "1/1 free" } else { "0/1 busy" };
    let memory = d.memory_gib.map_or_else(
        || "memory undisclosed".into(),
        |n| format!("{n} GiB offered"),
    );
    let runner = if d.runtime.starts_with("hearth/mlx-lm@") {
        "MLX"
    } else {
        "vLLM"
    };
    format!("{slots}   {runner:<4}   {memory}   {}", d.label)
}

pub(crate) fn lines(route: &Route, snap: &Snapshot) -> Vec<String> {
    let mut out = vec![
        "hearth   /   Network   /   Live advertisements".into(),
        format!("{}   Private to this account", route.owner.canonical_id()),
        format!(
            "{} advertised slots on this page   Generation only   No reservations",
            snap.page.rows.len()
        ),
    ];
    if snap.page.rows.is_empty() {
        out.push("No matching advertisements visible to you.".into());
    }
    for r in &snap.page.rows {
        out.push(format!("{}   {}", r.owner.member, offer(r)));
        out.push(format!("  member key   {}", r.owner.key));
        out.push(format!("  runtime      {}", r.disclosure.runtime));
        out.push(format!(
            "  slot         {}   expires {} UTC ms",
            r.slot, r.expires_ms
        ));
    }
    if let Some(next) = &snap.page.next {
        out.push(format!("Next page   list --after {next}"));
    }
    out
}

impl Action {
    fn execute(self, route: &Route) -> Output {
        let selection = match self {
            Self::Draft(opt) => return opt.run(route),
            Self::Plan(plan) => return plan.prepare(route),
            Self::Share(approval) => return approval.apply(route, advertise::Change::Announce),
            Self::Refresh {
                approval,
                sequence,
                state,
            } => return approval.apply(route, advertise::Change::Refresh(sequence, state)),
            Self::Withdraw(approval) => return approval.apply(route, advertise::Change::Withdraw),
            Self::List { after } => Selection::Page { after },
            Self::Show { slot } => Selection::Exact { slot },
        };
        let snap = observe(route, selection)?;
        Ok((
            json!({"ok":true,"observed_ms":snap.observed,"directory":snap.page,"reserved":false}),
            lines(route, &snap),
        ))
    }
}

pub fn run(opts: Options) -> ExitCode {
    let result = read::route(&opts.profile).and_then(|route| opts.action.execute(&route));
    match result {
        Ok((data, _)) if opts.json => machine::result(data),
        Ok((_, lines)) => {
            if crate::remote::print(&(lines.join("\n") + "\n")).is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) if opts.json => e.exit(),
        Err(e) => {
            eprintln!(
                "hearth network: {}. Check your pinned console profile, selection and controller clock.",
                e.code()
            );
            ExitCode::from(if e == Failure::Input { 2 } else { 3 })
        }
    }
}
