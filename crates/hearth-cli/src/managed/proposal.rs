use super::*;
use chrono::Utc;
use hearth_cli::setup::owner::{Route, proposal::Proposal};
use hearth_core::names::is_lower_hex;
use std::fs;
use std::io::{self, Write};

fn publish(path: &Path, write: impl FnOnce(&mut fs::File) -> io::Result<()>) -> io::Result<()> {
    let stage = path.with_extension(format!(
        "{}.part",
        draft::reference().map_err(|_| io::Error::other("temporary name unavailable"))?
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&stage)?;
    let installed =
        write(&mut file)
            .and_then(|_| file.sync_all())
            .and_then(|_| match fs::hard_link(&stage, path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                other => other,
            });
    drop(file);
    let cleaned = fs::remove_file(&stage);
    installed.and(cleaned)
}

pub(crate) fn directory(dir: &Path) -> PathBuf {
    dir.join("managed-v1")
}

fn file(dir: &Path, id: &str) -> Result<PathBuf, Failure> {
    if !is_lower_hex(id, 32) {
        return Err(Failure::Input);
    }
    Ok(dir.join(format!("managed-{id}.json")))
}

pub(crate) fn original(route: &Route, dir: &Path, id: &str) -> Result<Proposal, Failure> {
    if !draft::private(dir, &route.identity) {
        return Err(Failure::Unavailable);
    }
    let path = file(dir, id)?;
    let raw = draft::limited(&path, 800 * 1024)?;
    let proposal: Proposal = serde_json::from_str(&raw).map_err(|_| Failure::InvalidResponse)?;
    if proposal.id() != id {
        return Err(Failure::Unavailable);
    }
    Ok(proposal)
}

pub(crate) fn inspect(route: &Route, dir: &Path, id: &str) -> Result<(Proposal, Preview), Failure> {
    let proposal = original(route, dir, id)?;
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
    publish(&file(inbox, id)?, |file| file.write_all(&bytes)).map_err(|_| Failure::Unavailable)?;
    #[cfg(unix)]
    fs::File::open(inbox)
        .and_then(|f| f.sync_all())
        .map_err(|_| Failure::Unavailable)?;
    let (stored, preview) = inspect(&route, inbox, id)?;
    if stored != proposal
        || stored
            .state(&route, inbox)
            .map_err(|_| Failure::Unavailable)?
            != hearth_cli::setup::owner::proposal::ReviewState::Pending
        || !stored.pending_at(Utc::now().timestamp())
    {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_partial_write_never_claims_the_original_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sealed.json");
        let result = publish(&path, |f| {
            f.write_all(b"part")?;
            assert!(!path.exists());
            Err(io::Error::other("interrupted"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        publish(&path, |f| f.write_all(b"complete")).unwrap();
        publish(&path, |f| f.write_all(b"different")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"complete");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        }
    }
    #[test]
    fn a_concurrent_complete_publication_survives_an_interrupted_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sealed.json");
        assert!(
            publish(&path, |f| {
                f.write_all(b"part")?;
                publish(&path, |other| other.write_all(b"sealed"))?;
                assert_eq!(fs::read(&path)?, b"sealed");
                Err(io::Error::other("interrupted"))
            })
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"sealed");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
