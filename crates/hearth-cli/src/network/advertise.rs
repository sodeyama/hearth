use super::*;
use clap::ValueEnum;
use hearth_client::{
    capacity::{Audience, Disclosure, Notice},
    device::Target,
    document::{self, Record},
    managed::Account,
};
use hearth_core::names::is_lower_hex;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum State {
    Accepting,
    Busy,
}

#[derive(Debug, Args)]
pub(super) struct Plan {
    #[arg(long, help = "Exact ID from the private managed inventory.")]
    device: String,
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..),help="Exact installation generation.")]
    generation: u32,
    #[arg(long, help = "One local member, including @guild.")]
    viewer: String,
    #[arg(long, help = "Viewer's public key confirmed independently.")]
    viewer_key: String,
    #[arg(
        long,
        help = "Public label. Use a different label for each viewer. No host names or personal information."
    )]
    label: String,
    #[arg(
        long,
        help = "Full digest-pinned generation runtime offered on this machine."
    )]
    runtime: String,
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..),help="Optional GiB offered to this viewer. Never inferred.")]
    memory_gib: Option<u32>,
    #[arg(
        long,
        value_enum,
        help = "Report one free generation slot or one busy slot."
    )]
    state: State,
    #[arg(
        long,
        help = "Create a new private owner plan. Contains raw device identity. Do not share."
    )]
    out: PathBuf,
}

impl Plan {
    pub(super) fn prepare(self, route: &Route) -> Output {
        let target = Target {
            id: self.device,
            generation: self.generation,
        };
        let d = Disclosure {
            label: self.label,
            runtime: self.runtime,
            memory_gib: self.memory_gib,
            free: matches!(self.state, State::Accepting),
        };
        if !target.valid() || !d.valid() {
            return Err(Failure::Input);
        }
        let c = with_client(route, |client, rt| {
            let viewer = Account {
                guild: client.account().guild.clone(),
                member: self.viewer,
                key: self.viewer_key,
            };
            let audience = Audience {
                viewer,
                agreement: None,
            };
            if !audience.valid(&client.account().guild) {
                return Err(Failure::Input);
            }
            rt.block_on(machine::bounded(
                client.prepare_capacity(&target, &audience),
            ))
        })?;
        let expires = c
            .issued_ms
            .checked_add(LIFETIME_MS)
            .ok_or(Failure::InvalidResponse)?;
        let n = Notice {
            host: c.host,
            audience: c.audience,
            generation: c.generation,
            revision: c.revision,
            sequence: 1,
            observed_ms: c.issued_ms,
            expires_ms: expires,
            disclosure: Some(d.clone()),
        };
        let reference = n.reference();
        let who = &n.host.owner;
        let to = &n.audience.viewer;
        document::create(&self.out, &n).map_err(|_| Failure::Unavailable)?;
        let memory = d
            .memory_gib
            .map_or_else(|| "undisclosed".into(), |n| format!("{n} GiB offered"));
        let text = vec![
            "hearth   /   Private plan   /   Not advertised".into(),
            format!(
                "Device       {} generation {}",
                target.id, target.generation
            ),
            format!("Disclose     {}   member key {}", who.member, who.key),
            format!("Viewer       {}   member key {}", to.member, to.key),
            format!(
                "Operator     {}   broker key {}",
                to.guild.domain, to.guild.key
            ),
            format!(
                "Label        {}   one slot   {:?}   {}",
                d.label, self.state, memory
            ),
            format!("Runtime      {}", d.runtime),
            format!("Reference    {reference}"),
            format!("Confirm before {expires} UTC ms. A shared label can identify you."),
            "Only this member and the local operator should see this offer. No compute permission."
                .into(),
        ];
        Ok((
            json!({"ok":true,"reference":reference,"owner":who,"viewer":to,"operator":to.guild,
            "device":target,"disclosure":d,"confirm_before_ms":expires,"published":false,"compute_enabled":false}),
            text,
        ))
    }
}

#[derive(Debug, Args)]
pub(super) struct Apply {
    #[arg(
        long,
        help = "Private plan previously reviewed with this exact owner profile."
    )]
    plan: PathBuf,
    #[arg(
        long,
        help = "Full reviewed plan reference. A changed plan requires fresh confirmation."
    )]
    confirm: String,
}

pub(super) enum Change {
    Announce,
    Refresh(u32, State),
    Withdraw,
}

impl Apply {
    pub(super) fn apply(self, route: &Route, change: Change) -> Output {
        let mut n: Notice = document::read(&self.plan).map_err(|_| Failure::Input)?;
        if !is_lower_hex(&self.confirm, 64)
            || n.reference() != self.confirm
            || n.sequence != 1
            || n.disclosure.as_ref().is_none_or(|d| !d.valid())
            || n.audience.agreement.is_some()
            || n.expires_ms.checked_sub(n.observed_ms) != Some(LIFETIME_MS)
            || !n.host.valid()
            || !n.audience.valid(&n.host.owner.guild)
        {
            return Err(Failure::Input);
        }
        let now = Utc::now().timestamp_millis();
        if n.observed_ms <= 0 || now < n.observed_ms {
            return Err(Failure::Input);
        }
        match change {
            Change::Announce => {
                if now >= n.expires_ms {
                    return Err(Failure::Unavailable);
                }
            }
            Change::Refresh(sequence, state) => {
                if !(2..u32::MAX).contains(&sequence) {
                    return Err(Failure::Input);
                }
                n.sequence = sequence;
                n.disclosure.as_mut().ok_or(Failure::Input)?.free =
                    matches!(state, State::Accepting);
            }
            Change::Withdraw => {
                n.disclosure = None;
                n.sequence = u32::MAX;
                n.revision = n.revision.checked_add(1).ok_or(Failure::Input)?;
            }
        }
        n.observed_ms = now;
        n.expires_ms = now.checked_add(LIFETIME_MS).ok_or(Failure::Input)?;
        let changed = with_client(route, |client, rt| {
            if &n.host.owner != client.account() {
                return Err(Failure::Input);
            }
            let key = hearth_client::Credentials::load(&route.identity)
                .map_err(|_| Failure::Unavailable)?;
            if key.identity != route.owner || key.key.public_key() != n.host.owner.key {
                return Err(Failure::Unavailable);
            }
            let signed = n.clone().sign(&key.key).map_err(|_| Failure::Input)?;
            rt.block_on(machine::bounded(client.update_capacity(&signed)))
        })?;
        let withdrawal = n.disclosure.is_none();
        let state = match (withdrawal, changed) {
            (_, false) => "Already recorded. No extension.",
            (true, true) => "Withdrawn. Running work and reservations are unchanged.",
            (false, true) => "Observation recorded. No work or audit access granted.",
        };
        let mut lines = vec![
            state.into(),
            format!(
                "Viewer   {}   sequence {}",
                n.audience.viewer.member, n.sequence
            ),
        ];
        if !withdrawal {
            lines.push(format!(
                "Expires by {} UTC ms. Refresh in 15 seconds only on a new observation.",
                n.expires_ms
            ));
        }
        Ok((
            json!({"ok":true,"changed":changed,"withdrawal":withdrawal,"slot":n.generation,
            "sequence":n.sequence,"expires_by_ms":(!withdrawal).then_some(n.expires_ms),
            "next_sequence":(!withdrawal).then(||n.sequence.checked_add(1).filter(|v|*v!=u32::MAX)),"compute_enabled":false}),
            lines,
        ))
    }
}
