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
