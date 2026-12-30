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
