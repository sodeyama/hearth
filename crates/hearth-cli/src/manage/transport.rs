use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::tui::channel::Channel;
use hearth_cli::setup::error::{Fault, Result};
use hearth_cli::setup::grants;
use hearth_cli::setup::input;
use hearth_cli::setup::operation::Operation;
use hearth_cli::setup::store::{self, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    grant: String,
    profile: String,
    operation: Operation,
}

fn receive(peer: &mut UnixStream) -> Result<Value> {
    let end = Instant::now() + DEADLINE;
    let mut data = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let time = end
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(Fault::Offline)?;
        peer.set_read_timeout(Some(time))?;
        let n = peer.read(&mut buffer).map_err(|_| Fault::Offline)?;
        if n == 0 {
            break;
        }
        if data.len() + n > input::LIMIT {
            return Err(Fault::Input("size"));
        }
        data.extend_from_slice(&buffer[..n]);
    }
    input::json(std::str::from_utf8(&data).map_err(|_| Fault::Input("utf8"))?)
}

fn send(peer: &mut UnixStream, message: &impl Serialize) -> Result<()> {
    let text = store::encode(message)?;
    if text.len() > input::LIMIT {
        return Err(Fault::Input("size"));
    }
    peer.set_write_timeout(Some(DEADLINE))?;
    peer.write_all(text.as_bytes())
        .map_err(|_| Fault::Offline)?;
    peer.shutdown(std::net::Shutdown::Write)
        .map_err(|_| Fault::Offline)
}

fn exchange(peer: &mut UnixStream, request: &Request) -> Result<Value> {
    send(peer, request)?;
    let reply = receive(peer).map_err(|err| {
        if err == Fault::Offline {
            err
        } else {
            Fault::InvalidResponse
        }
    })?;
    if reply["version"] != 1 || reply.as_object().is_none_or(|obj| obj.len() != 3) {
        return Err(Fault::InvalidResponse);
    }
    match reply["ok"].as_bool() {
        Some(true) if reply["data"].is_object() => Ok(reply["data"].clone()),
        Some(false) => Err(match reply["code"].as_u64() {
            Some(2) => Fault::Input("request"),
            Some(3) => Fault::Unavailable,
            Some(4) => Fault::Offline,
            Some(6) => Fault::Conflict,
            Some(7) => Fault::Approval,
            _ => Fault::InvalidResponse,
        }),
        _ => Err(Fault::InvalidResponse),
    }
}

pub fn call(path: &Path, owner: u32, grant: &str, profile: &str, op: Operation) -> Result<Value> {
    grants::separate(owner)?;
    if !path.is_absolute() {
        return Err(Fault::Input("via"));
    }
    if let Ok(metadata) = std::fs::symlink_metadata(path)
        && (metadata.uid() != owner || !metadata.file_type().is_socket())
    {
        return Err(Fault::Unavailable);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = runtime
        .block_on(async {
            tokio::time::timeout(DEADLINE, tokio::net::UnixStream::connect(path)).await
        })
        .map_err(|_| Fault::Offline)?
        .map_err(|_| Fault::Offline)?;
    if socket.peer_cred()?.uid() != owner {
        return Err(Fault::Unavailable);
    }
    let mut peer = socket.into_std()?;
    peer.set_nonblocking(false)?;
    exchange(
        &mut peer,
        &Request {
            version: 1,
            grant: grant.into(),
            profile: profile.into(),
            operation: op,
        },
    )
}

fn dispatch(
    peer: &mut UnixStream,
    db: &mut Store,
    permit: &grants::Permit,
    bound: Instant,
) -> Result<Value> {
    let req: Request =
        serde_json::from_value(receive(peer)?).map_err(|_| Fault::Input("request"))?;
    if req.version != 1 || req.grant != permit.id || req.profile != permit.profile {
        return Err(Fault::Unavailable);
    }
    db.delegate_checked(
        &permit.profile,
        permit.uid,
        &permit.id,
        &req.operation,
        || {
            if Instant::now() >= bound {
                return Err(Fault::Unavailable);
            }
            Ok(chrono::Utc::now().timestamp())
        },
    )
}

pub fn serve(db: &mut Store, profile: &str, grant: &str, path: &Path) -> Result<Value> {
    let now = || chrono::Utc::now().timestamp();
    let permit = grants::lookup(&db.conn, grant)?;
    permit.active(permit.uid, profile, now())?;
    let bound = Instant::now()
        + Duration::from_secs((permit.expires_at - now()).clamp(0, grants::MAX_TTL) as u64);
    let channel = Channel::bind(path, permit.uid)?;
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let mut handled = 0u64;
    while !stop.load(Ordering::Relaxed) && Instant::now() < bound {
        if grants::lookup(&db.conn, grant)?
            .active(permit.uid, profile, now())
            .is_err()
        {
            break;
        }
        let mut peer = match channel.accept_authorized() {
            Ok(Some(peer)) => peer,
            Ok(None) => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let outcome = match dispatch(&mut peer, db, &permit, bound) {
            Ok(data) => json!({"version":1,"ok":true,"data":data}),
            Err(e) => json!({"version":1,"ok":false,"code":e.code().0}),
        };
        let _ = send(&mut peer, &outcome);
        handled += 1;
    }
    Ok(json!({"status":"closed","requests":handled}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_cli::setup::plan::Change;
    use hearth_cli::setup::schema::Role;
    use tempfile::tempdir;
    #[test]
    fn frames_are_unique_bounded_and_reject_unversioned_replies() {
        let (mut tx, mut rx) = UnixStream::pair().unwrap();
        tx.write_all(br#"{"version":1,"version":1}"#).unwrap();
        tx.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(receive(&mut rx).is_err());
        let (mut tx, mut rx) = UnixStream::pair().unwrap();
        let op = Operation::Overview;
        assert_eq!(
            send(&mut tx, &"a".repeat(input::LIMIT)),
            Err(Fault::Input("size"))
        );
        send(&mut tx, &json!({"ok":true,"data":{}})).unwrap();
        let req = Request {
            version: 1,
            profile: "solo".into(),
            grant: "id".into(),
            operation: op,
        };
        assert_eq!(exchange(&mut rx, &req), Err(Fault::InvalidResponse));
    }
    #[test]
    fn a_valid_request_still_requires_a_separate_peer() {
        let uid = grants::owner_id().unwrap();
        if uid == 0 {
            return;
        }
        let helper = if uid == 42001 { 42002 } else { 42001 };
        let dir = tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("private"), true).unwrap();
        let path = dir.path().join("service");
        let channel = Channel::bind(&path, helper).unwrap();
        let _intruder = UnixStream::connect(&path).unwrap();
        assert!(channel.accept_authorized().unwrap().is_none());
        assert!(call(&path, uid, "grant", "solo", Operation::Overview).is_err());
        let roles = [Role::Worker].into();
        let permit = store
            .issue(
                "solo",
                helper,
                60,
                grants::Rule::Bootstrap { roles },
                chrono::Utc::now().timestamp(),
            )
            .unwrap();
        let make = |profile: &str| Request {
            version: 1,
            grant: permit.id.clone(),
            profile: profile.into(),
            operation: Operation::Plan {
                change: Change::Setup {
                    roles: [Role::Worker].into(),
                    settings: Default::default(),
                },
                expected: Some(0),
            },
        };
        let process = |db: &mut Store, req| {
            let (mut tx, mut rx) = UnixStream::pair().unwrap();
            send(&mut tx, &req).unwrap();
            dispatch(&mut rx, db, &permit, Instant::now() + DEADLINE)
        };
        assert_eq!(process(&mut store, make("other")), Err(Fault::Unavailable));
        assert_eq!(process(&mut store, make("solo")).unwrap()["intake"], "off");
    }
}
