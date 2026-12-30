use super::*;
use chrono::Utc;
use hearth_cli::setup::owner::{Route, proposal::Proposal};
use hearth_core::names::is_lower_hex;
use std::fs;

pub(crate) fn directory(dir: &Path) -> PathBuf {
    dir.join("managed-v1")
}

fn file(dir: &Path, id: &str) -> Result<PathBuf, Failure> {
    if !is_lower_hex(id, 32) {
        return Err(Failure::Input);
    }
    Ok(dir.join(format!("managed-{id}.json")))
}

pub(crate) fn inspect(route: &Route, dir: &Path, id: &str) -> Result<(Proposal, Preview), Failure> {
    if !draft::private(dir, &route.identity) {
        return Err(Failure::Unavailable);
    }
    let path = file(dir, id)?;
    let raw = draft::limited(&path, 800 * 1024)?;
    let proposal: Proposal = serde_json::from_str(&raw).map_err(|_| Failure::InvalidResponse)?;
    let p = proposal
        .inspect(route, dir, id)
        .map_err(|_| Failure::Unavailable)?;
    if read::route(&route.name)? != *route {
        return Err(Failure::Unavailable);
    }
    Ok((proposal, p))
}

pub(super) fn export(
    template: &Path,
    inventory: &Path,
    selected: Vec<String>,
    profile: &str,
    dir: &Path,
    out: &Path,
) -> Output {
    if !matches!(fs::symlink_metadata(out),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        || out
            .parent()
            .is_none_or(|p| !p.as_os_str().is_empty() && !p.is_dir())
    {
        return Err(Failure::Input);
    }
    let route = read::route(profile)?;
    let raw = draft::limited(template, 64 * 1024)?;
    let data = draft::limited(inventory, 64 * 1024)?;
    draft::Draft::inbox(dir, &route.identity)?;
    let root = directory(dir);
    let inbox = root.as_path();
    draft::Draft::inbox(inbox, &route.identity)?;
    let (proposal, _) =
        Proposal::prepare(&route, inbox, raw, data, selected, Utc::now().timestamp()).map_err(
            |e| match e {
                hearth_cli::setup::error::Fault::Input(_) => Failure::Input,
                _ => Failure::Unavailable,
            },
        )?;
    if read::route(profile)? != route {
        return Err(Failure::Unavailable);
    }
    let proposal = proposal
        .retain(&route, inbox)
        .map_err(|_| Failure::Unavailable)?;
    let id = proposal.id();
    let bytes = serde_json::to_vec(&proposal).map_err(|_| Failure::InvalidResponse)?;
    if bytes.len() > 800 * 1024 {
        return Err(Failure::Input);
    }
    match draft::exclusive(&file(inbox, id)?, &bytes) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        _ => return Err(Failure::Unavailable),
    }
    #[cfg(unix)]
    fs::File::open(inbox)
        .and_then(|f| f.sync_all())
        .map_err(|_| Failure::Unavailable)?;
    let (stored, preview) = inspect(&route, inbox, id)?;
    if stored != proposal || !stored.pending_at(Utc::now().timestamp()) {
        return Err(Failure::Unavailable);
    }
    crate::agent::planning::handoff_proposal(&stored, &preview, out)?;
    let mut lines = review(&preview);
    lines.push(format!(
        "Local proposal {id}   Expires {}",
        read::timestamp(stored.expires() * 1000)
    ));
    lines.push("Owner review required. Run time unknown. No reservation or submission.".into());
    Ok((
        json!({"ok":true,"draft_id":id,"expires_at":stored.expires(),"state":"needs_owner",
        "preview":preview,"managed_submission":false,"submitted":false,"reserved":false,"posted_ncu":0,
        "duration_seconds":null,"budget_ncu":null,"bond_ncu":null,"extra_scoring_possible":true}),
        lines,
    ))
}
