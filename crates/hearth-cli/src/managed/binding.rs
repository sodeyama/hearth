use super::*;
use hearth_cli::setup::enrollment;
use hearth_client::{
    document::{self, Record},
    managed::Host,
};
use hearth_core::SecretKey;
use std::io::{self, IsTerminal, Read};

fn key(input: impl Read) -> Result<SecretKey, Failure> {
    let mut data = String::new();
    input
        .take(67)
        .read_to_string(&mut data)
        .map_err(|_| Failure::Input)?;
    let key = data
        .strip_suffix("\r\n")
        .or_else(|| data.strip_suffix('\n'))
        .unwrap_or(&data);
    SecretKey::from_secret_hex(key).map_err(|_| Failure::Input)
}

fn from_pipe() -> Result<SecretKey, Failure> {
    let input = io::stdin();
    if input.is_terminal() {
        return Err(Failure::Input);
    }
    key(input.lock())
}

pub(super) fn public() -> Output {
    let public_key = from_pipe()?.public_key();
    Ok((
        json!({"ok":true,"execution_public_key":public_key,"intake":false}),
        vec![public_key],
    ))
}

pub(super) fn prove(profile: &str, revision: u32, file: &Path, out: &Path) -> Output {
    let host: Host = document::read(file).map_err(|_| Failure::Input)?;
    let record = enrollment::execution::prove(profile, revision, &host, &from_pipe()?)
        .map_err(|_| Failure::Unavailable)?;
    let reference = record.binding.body.reference();
    let expires = record.binding.body.expires;
    document::create(out, &record).map_err(|_| Failure::Input)?;
    Ok((json!({"ok":true,"binding":reference,"expires_at_ms":expires,"intake":false,"registration_issued":false}),
      vec![format!("Binding {reference}"),format!("Confirm by {}",read::timestamp(expires)),
      "Execution key proved locally. Owner confirmation and controller registration required. Intake off.".into()]))
}

use hearth_client::{
    Credentials,
    device::{Command, Response},
    managed::BindingRequest,
};

pub(super) fn review(
    profile: &str,
    pin_file: &Path,
    request_file: &Path,
    confirmation: Option<(&str, &Path)>,
) -> Output {
    let pin: Host = document::read(pin_file).map_err(|_| Failure::Input)?;
    let request: BindingRequest = document::read(request_file).map_err(|_| Failure::Input)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::Offline)?;
    let _guard = runtime.enter();
    let (route, client) =
        hearth_cli::setup::owner::Route::current(profile).ok_or(Failure::Unavailable)?;
    if !route.matches_host(&pin) || request.binding.body.host != pin {
        return Err(Failure::Unavailable);
    }
    let (response, clock) = runtime.block_on(machine::bounded(client.observe(Command::List)))?;
    let Response::Inventory { devices } = response else {
        return Err(Failure::InvalidResponse);
    };
    let row = devices
        .iter()
        .find(|d| d.target == pin.device.target)
        .ok_or(Failure::Unavailable)?;
    if read::route(profile)? != route {
        return Err(Failure::Unavailable);
    }
    let now = chrono::Utc::now().timestamp_millis();
    if !clock.fresh(row) || clock.observed().abs_diff(now.div_euclid(1000)) > 10 {
        return Err(Failure::Unavailable);
    }
    let reference = request.review(&pin, row, now).ok_or(Failure::Unavailable)?;
    let deadline = request.binding.body.expires;
    let target = &pin.device.target;
    let mut lines = vec![
        "Private execution registration. Verify these details independently.".to_owned(),
        format!("Member      {}   {}", pin.owner.member, pin.owner.key),
        format!(
            "Controller  {}   {}",
            pin.owner.guild.domain, pin.owner.guild.key
        ),
        format!(
            "Device      {}   generation {}",
            target.id, target.generation
        ),
        format!("Control     {}", request.pairing.device_key),
        format!("Pairing     {}", pin.device.pairing),
        format!("Execution   {}", pin.device.execution),
        format!("Enforcer    {}", pin.enforcer),
        format!("Pool        {}", pin.pool),
        format!("Instance    {}", pin.instance),
        format!("Expires     {}", read::timestamp(deadline)),
        format!("Binding     {reference}"),
    ];
    if let Some((expected, out)) = confirmation {
        let owner = Credentials::load(&route.identity).map_err(|_| Failure::Unavailable)?;
        if owner.identity != route.owner || read::route(profile)? != route || !clock.fresh(row) {
            return Err(Failure::Unavailable);
        }
        let at = chrono::Utc::now().timestamp_millis();
        if at < now || clock.observed().abs_diff(at.div_euclid(1000)) > 10 {
            return Err(Failure::Unavailable);
        }
        let record = request
            .confirm(&pin, row, expected, &owner.key, at)
            .ok_or(Failure::Unavailable)?;
        document::create(out, &record).map_err(|_| Failure::Input)?;
        lines.push(
            "Enrollment signed. The controller must register the exact binding. Intake off.".into(),
        );
    } else {
        lines.push("Review only. No signature or registration. Intake off.".into());
    }
    Ok((
        json!({"ok":true,"host":pin,"control":request.pairing.device_key,"binding":reference,
        "expires_at_ms":deadline,"approved":confirmation.is_some(),"intake":false}),
        lines,
    ))
}

pub(super) fn register(
    profile: &str,
    expected_revision: u32,
    pin: &Path,
    proof: &Path,
    confirmation: &str,
) -> Output {
    use hearth_cli::setup::{roots, schema::Role, store, supervisor};
    use hearth_client::{auth::sha256_hex, managed::Registration};
    use hearth_daemon::Broker;
    use rusqlite::TransactionBehavior;

    let host: Host = document::read(pin).map_err(|_| Failure::Input)?;
    let record: Registration = document::read(proof).map_err(|_| Failure::Input)?;
    if host != record.binding.body.host
        || !host.valid()
        || confirmation != record.binding.body.reference()
        || !record.binding.authentic(&host.device.execution)
        || !record.approval.authentic(&host.owner.key)
        || record.approval.body.binding != confirmation
    {
        return Err(Failure::Unavailable);
    }
    let mut db = store::Store::open(&store::home().map_err(|_| Failure::Unavailable)?, false)
        .map_err(|_| Failure::Unavailable)?;
    let tx = db
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| Failure::Unavailable)?;
    let (revision, p) = store::load(&tx, profile, None).map_err(|_| Failure::Unavailable)?;
    if revision == 0
        || revision != expected_revision
        || !p.roles.contains(&Role::Controller)
        || p.get("controller.device_control") != true
    {
        return Err(Failure::Unavailable);
    }
    p.validate().map_err(|_| Failure::Unavailable)?;
    roots::isolated(&tx, &db.root, profile, &p).map_err(|_| Failure::Unavailable)?;
    let cfg = p
        .resolved(&roots::base(&db.root, profile))
        .and_then(|p| p.guild())
        .map_err(|_| Failure::Unavailable)?;
    if cfg.domain != host.owner.guild.domain
        || !cfg
            .data_dir
            .join("guild.db")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    {
        return Err(Failure::Unavailable);
    }
    let pin_hash = sha256_hex(host.owner.guild.key.as_bytes());
    if roots::controller_key(&cfg, true)
        .map_err(|_| Failure::Unavailable)?
        .as_ref()
        != Some(&pin_hash)
    {
        return Err(Failure::Unavailable);
    }
    if supervisor::running(&db.root, profile, Role::Controller).map_err(|_| Failure::Unavailable)? {
        let status = supervisor::status(
            &tx,
            profile,
            Role::Controller,
            chrono::Utc::now().timestamp(),
        )
        .map_err(|_| Failure::Unavailable)?;
        if status["restart_required"] != false
            || status["stop_requested"] != false
            || status["running"] != true
        {
            return Err(Failure::Unavailable);
        }
    }
    let broker = Broker::open(cfg)
        .map_err(|_| Failure::Unavailable)?
        .with_managed_credentials(true, Some(&pin_hash))
        .map_err(|_| Failure::Unavailable)?;
    let added = broker
        .enroll_execution(&host, &record)
        .map_err(|_| Failure::Unavailable)?;
    let when = broker
        .enrollment_time(&host, &record)
        .map_err(|_| Failure::Unavailable)?;
    tx.commit().map_err(|_| Failure::Unavailable)?;
    let state = if added {
        "Registered"
    } else {
        "Already registered"
    };
    Ok((
        json!({"ok":true,"binding":confirmation,"registered_at_ms":when,"created":added,"intake":false,"consent_issued":false}),
        vec![
            format!("{state}   {confirmation}   {}", read::timestamp(when)),
            "Execution binding only. No local permission issued. Intake off.".into(),
        ],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_exactly_one_execution_seed_from_a_pipe() {
        let seed = "a3".repeat(32);
        for end in ["", "\n", "\r\n"] {
            let input = format!("{seed}{end}");
            assert_eq!(
                key(input.as_bytes()).unwrap().public_key(),
                SecretKey::from_seed([0xa3; 32]).public_key()
            );
        }
        for bad in [
            "",
            "\n",
            "public",
            "0",
            &format!("{seed}\n\n"),
            &format!("{seed}\nextra"),
            &format!("{seed}00"),
            &format!(" {seed}"),
        ] {
            assert!(key(bad.as_bytes()).is_err());
        }
    }
}
