use crate::Command;
use crate::machine::Failure;
use crate::remote::{Connection, RemoteCommand};
use clap::{ArgMatches, parser::ValueSource};
use hearth_cli::setup::{
    operation,
    schema::Role,
    settings::Profile,
    store::{self, Store},
};
use std::path::PathBuf;

pub fn resolve(command: &mut Command, matches: &ArgMatches) -> Result<(), Failure> {
    let Some((_, args)) = matches.subcommand() else {
        return Ok(());
    };
    match command {
        Command::Remote(op) => {
            let c = match op {
                RemoteCommand::Keygen { .. } => return Ok(()),
                RemoteCommand::Submit { connection, .. }
                | RemoteCommand::Status { connection, .. }
                | RemoteCommand::Balance { connection, .. }
                | RemoteCommand::Fetch { connection, .. }
                | RemoteCommand::Publish { connection, .. }
                | RemoteCommand::Cancel { connection, .. } => connection,
            };
            selected(c, None, args)?;
        }
        Command::Watch(w) => {
            selected(&mut w.connection, None, args)?;
        }
        Command::Handoff(h) => {
            selected(&mut h.connection, Some(&mut h.inbox), args)?;
            if (h.template.is_some() || h.review.is_some()) && h.inbox.is_none() {
                return Err(Failure::Input);
            }
        }
        Command::Tui(t)
            if t.display.is_some() || t.invitation.is_some() || t.managed_draft.is_some() => {}
        Command::Tui(t) if t.managed.is_some() || t.managed_stop.is_some() || t.network => {
            if ["identity", "broker", "inbox"]
                .into_iter()
                .any(|key| args.value_source(key) == Some(ValueSource::CommandLine))
            {
                return Err(Failure::Input);
            }
        }
        Command::Tui(t) if t.services => {
            t.refresh = 1;
        }
        Command::Tui(t) => {
            if let Some(p) = selected(&mut t.connection, Some(&mut t.inbox), args)? {
                t.refresh = p.get("console.refresh_secs").as_u64().unwrap_or(5);
                if let Some(id) = &t.device {
                    if !hearth_core::names::is_lower_hex(id, 32) {
                        return Err(Failure::Input);
                    }
                    t.devices = true;
                }
                if t.devices {
                    if !p.get("console.broker_key").is_string()
                        || p.get("console.broker") != t.connection.broker
                        || p.get("console.identity").as_str().map(std::path::Path::new)
                            != Some(&t.connection.identity)
                    {
                        return Err(Failure::Input);
                    }
                    t.start = "devices".into();
                    return Ok(());
                }
                t.start = p
                    .get("console.start_page")
                    .as_str()
                    .unwrap_or("auto")
                    .to_string();
            }
        }
        _ => (),
    }
    Ok(())
}

fn selected(
    c: &mut Connection,
    inbox: Option<&mut Option<PathBuf>>,
    args: &ArgMatches,
) -> Result<Option<Profile>, Failure> {
    let Some(name) = c.profile.as_ref() else {
        return Ok(None);
    };
    let store = Store::open(&store::home().map_err(|_| Failure::Unavailable)?, false)
        .map_err(|_| Failure::Unavailable)?;
    let (_, p) = operation::current(&store, name).map_err(|_| Failure::Unavailable)?;
    if !p.roles.contains(&Role::Console) {
        return Err(Failure::Unavailable);
    }
    defaults(c, inbox, args, &p);
    Ok(Some(p))
}

fn defaults(
    c: &mut Connection,
    inbox: Option<&mut Option<PathBuf>>,
    args: &ArgMatches,
    p: &Profile,
) {
    let defaulted = |key: &str| {
        matches!(
            args.value_source(key),
            None | Some(ValueSource::DefaultValue)
        )
    };
    if defaulted("broker") {
        c.broker = p.get("console.broker").as_str().unwrap().to_owned();
    }
    if defaulted("identity") {
        c.identity = p
            .get("console.identity")
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_default();
    }
    if let Some(inbox) = inbox
        && defaulted("inbox")
    {
        *inbox = p.get("console.inbox").as_str().map(PathBuf::from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cli;
    use clap::{CommandFactory, FromArgMatches};
    use serde_json::json;

    #[test]
    fn explicit_flags_even_when_equal_to_parser_defaults_win_over_the_profile() {
        let mut p = Profile::default();
        p.settings
            .insert("console.identity".into(), json!("/test/key"));
        p.settings
            .insert("console.inbox".into(), json!("/test/box"));
        p.settings
            .insert("console.broker".into(), json!("https://guild.example"));
        for (args, expected) in [
            (
                vec!["hearth", "tui", "--profile", "solo"],
                "https://guild.example",
            ),
            (
                vec![
                    "hearth",
                    "tui",
                    "--profile",
                    "solo",
                    "--broker",
                    "http://127.0.0.1:7717",
                ],
                "http://127.0.0.1:7717",
            ),
        ] {
            let mut cmd = Cli::command();
            let tui = cmd.find_subcommand_mut("tui").unwrap();
            *tui = tui
                .clone()
                .mut_arg("identity", |a| a.env(None::<&str>))
                .mut_arg("broker", |a| a.env(None::<&str>))
                .mut_arg("inbox", |a| a.env(None::<&str>));
            let parsed = cmd.try_get_matches_from(args).unwrap();
            let Command::Tui(mut t) = Cli::from_arg_matches(&parsed).unwrap().command else {
                panic!()
            };
            let (_, sub) = parsed.subcommand().unwrap();
            defaults(&mut t.connection, Some(&mut t.inbox), sub, &p);
            assert_eq!(t.connection.broker, expected);
            assert_eq!(t.connection.identity, PathBuf::from("/test/key"));
            assert_eq!(t.inbox, Some("/test/box".into()));
        }
    }
}
