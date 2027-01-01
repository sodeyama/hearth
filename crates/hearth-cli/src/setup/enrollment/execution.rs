use crate::setup::{
    enrollment::{self, Enrollment},
    error::{Fault, Result},
    settings::Profile,
    sharing,
    store::{self, Store},
};
use hearth_client::managed::{BindingRequest, Host};
use hearth_core::SecretKey;
use rusqlite::{Connection, TransactionBehavior};
use std::path::Path;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod screen;

pub fn prove(name: &str, revision: u32, pin: &Host, key: &SecretKey) -> Result<BindingRequest> {
    let mut db = Store::open(&store::home()?, false)?;
    let tx = db
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (_, e, _) = confirmed(&tx, &db.root, name, revision)?;
    let now = chrono::Utc::now().timestamp_millis();
    if !recent(&e, now) {
        return Err(Fault::Unavailable);
    }
    let signed =
        BindingRequest::issue(e.pairing, pin, key, store::id()?, now).ok_or(Fault::Unavailable)?;
    tx.commit()?;
    Ok(signed)
}

fn recent(e: &Enrollment, now: i64) -> bool {
    e.last.is_some_and(|reply| {
        (0..hearth_client::device::FRESH).contains(&now.div_euclid(1000).saturating_sub(reply))
    })
}

fn confirmed(
    db: &Connection,
    root: &Path,
    name: &str,
    revision: u32,
) -> Result<(Profile, Enrollment, u32)> {
    let (current, settings) = store::load(db, name, None)?;
    if revision == 0 || current != revision {
        return Err(Fault::Conflict);
    }
    let url = enrollment::configured(db, root, name)?;
    let e = enrollment::latest(db, name)?.ok_or(Fault::Unavailable)?;
    let state = sharing::summary(db, name)?;
    let barrier = state["barrier"]
        .as_u64()
        .and_then(|i| u32::try_from(i).ok())
        .ok_or(Fault::Unavailable)?;
    if url != e.url
        || e.state != "confirmed"
        || e.pending_ack()
        || e.sequence == 0
        || state["emergency_locked"] != false
        || matches!(
            state["last_check"].as_str(),
            Some("queued" | "starting" | "running")
        )
    {
        return Err(Fault::Unavailable);
    }
    enrollment::key(root, &e.pairing)?;
    Ok((settings, e, barrier))
}
