use std::io::{self, Write};
use std::process::ExitCode;

use clap::{Arg, Command, CommandFactory};
use serde_json::{Value, json};

use crate::{Cli, machine};
use hearth_cli::setup::schema;

fn guide() -> String {
    include_str!("guide.txt").replace(
        "@GUILD_SCHEMA@",
        &hearth_daemon::GUILD_SCHEMA_VERSION.to_string(),
    )
}

pub fn intercept() -> Option<ExitCode> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.is_empty() || args.iter().any(|s| s == "--") {
        return None;
    }
    let json = args.iter().any(|s| s == "--json");
    let mut path = args
        .iter()
        .filter(|s| *s != "--json")
        .map(|s| s.to_str())
        .collect::<Option<Vec<_>>>()?;
    match path.as_slice() {
        ["help", ..] => {
            path.remove(0);
        }
        [.., "-h" | "--help"] => {
            path.pop();
        }
        _ => return None,
    }
    if path.iter().any(|s| s.starts_with('-')) {
        return None;
    }
    let mut entries = Vec::new();
    for (name, mut cmd) in [
        ("hearth", Cli::command()),
        ("hearthd", hearth_daemon::commands::Cli::command()),
    ] {
        cmd = cmd.color(clap::ColorChoice::Never).term_width(96);
        cmd.build();
        if path.is_empty() {
            collect(&mut cmd, name, &mut entries);
        } else if (name == "hearthd") == (path[0] == "hearthd") {
            let parts = if name == "hearthd" {
                &path[1..]
            } else {
                &path[..]
            };
            let mut node = &mut cmd;
            for part in parts {
                node = node.find_subcommand_mut(part)?;
            }
            entries.push(entry(
                node,
                format!("{name} {}", parts.join(" ")).trim_end(),
            ));
        }
    }
    if entries.is_empty() {
        return None;
    }
    let full = path.is_empty();
    if json {
        let mut data = json!({"release":env!("CARGO_PKG_VERSION"),"commands":entries});
        if full || path.as_slice() == ["setup"] {
            data["setup"] = setup_flow();
        }
        if full {
            data["capabilities"] = json!({"profile_format":1,"plan_version":1,"plan_ttl_seconds":hearth_cli::setup::plan::LIFETIME,
                 "guild_schema_version":hearth_daemon::GUILD_SCHEMA_VERSION,
                 "membership_application_version":1,"offline_introduction_version":1,"introduced_work":false,
                 "managed_preview_version":1,"managed_observation_version":1,"managed_submission":false,
                 "host_observation_version":1,"managed_capacity_version":1,
                 "audit_pool_version":1,
                 "agent_brief_version":1,"agent_setup_version":1,"agent_managed_proposal_version":1,
                 "agent_managed_progress_version":1,"managed_audit_expiry_version":1,
                 "execution_registration_version":1,
                 "environment":["HEARTH_HOME","HEARTH_BROKER","HEARTH_IDENTITY","HEARTH_INBOX"],
                 "worker_diagnostics_version":1,"managed_intake":false,"local_stop_version":1,"local_slot_check":cfg!(any(target_os="macos",target_os="linux")),"private_control_version":1,"private_display_version":1,"device_control_default":false,"service_install":cfg!(any(target_os="macos",target_os="linux")),"service_foreground":cfg!(any(target_os="macos",target_os="linux")),"isolated_grants":cfg!(any(target_os="macos",target_os="linux"))});
            data["guide"] = guide().into();
            data["settings"] = json!(schema::descriptions(&schema::fields()));
            data["runtimes"] = schema::runners();
        }
        Some(machine::result(json!({"ok":true,"data":data})))
    } else {
        Some(match print(&entries, full) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        })
    }
}

fn setup_flow() -> Value {
    use hearth_cli::setup::error::Fault;
    let errors = [
        Fault::Input("field"),
        Fault::Unavailable,
        Fault::Offline,
        Fault::InvalidResponse,
        Fault::Conflict,
        Fault::Approval,
    ]
    .map(|fault| {
        let (exit, code, next) = fault.code();
        json!({"exit":exit,"code":code,"next_action":next})
    });
    json!({
        "version":1,
        "commands":{
            "schema":"hearth config schema",
            "plan":"hearth setup plan",
            "validate":"hearth config validate",
            "diff":"hearth config diff",
            "apply":"hearth setup apply",
            "receipt":"hearth operation status",
            "saved":"hearth setup status",
            "diagnose":"hearth doctor"
        },
        "approval":{"field":"approval_required","command":"hearth approve","automatic":false},
        "receipt":{"scope":["target","profile","request_id"],"check_before_retry":true},
        "intake":"off",
        "errors":errors
    })
}

fn collect(cmd: &mut Command, path: &str, entries: &mut Vec<Value>) {
    entries.push(entry(cmd, path));
    for sub in cmd.get_subcommands_mut() {
        if sub.get_name() != "help" {
            collect(sub, &format!("{path} {}", sub.get_name()), entries);
        }
    }
}

fn entry(cmd: &mut Command, path: &str) -> Value {
    let args = cmd
        .get_arguments()
        .map(|arg| describe(cmd, arg))
        .collect::<Vec<_>>();
    json!({"path":path, "arguments":args,
        "summary":cmd.get_about().map(ToString::to_string),
        "aliases":cmd.get_all_aliases().collect::<Vec<_>>(),
        "help":cmd.render_long_help().to_string()})
}

fn kind(arg: &Arg) -> &'static str {
    use std::any::TypeId;
    let id = arg.get_value_parser().type_id();
    if arg
        .get_num_args()
        .is_some_and(|arity| arity.max_values() == 0)
    {
        "flag"
    } else if !arg.get_possible_values().is_empty() {
        "enum"
    } else if id == TypeId::of::<std::path::PathBuf>() {
        "path"
    } else if [
        TypeId::of::<usize>(),
        TypeId::of::<u64>(),
        TypeId::of::<u32>(),
        TypeId::of::<u16>(),
        TypeId::of::<u8>(),
        TypeId::of::<i64>(),
        TypeId::of::<i32>(),
    ]
    .iter()
    .any(|t| id == *t)
    {
        "integer"
    } else if id == TypeId::of::<f64>() {
        "number"
    } else if id == TypeId::of::<bool>() {
        "boolean"
    } else {
        "string"
    }
}

fn describe(cmd: &Command, arg: &Arg) -> Value {
    let values = arg.get_possible_values();
    let conflicts = cmd.get_arg_conflicts_with(arg);
    let names = arg
        .get_value_names()
        .unwrap_or_default()
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>();
    json!({
        "id":arg.get_id().as_str(), "short":arg.get_short(),"long":arg.get_long(),
        "value_type":kind(arg),"aliases":arg.get_all_aliases().unwrap_or_default(),"delimiter":arg.get_value_delimiter(),
        "required":arg.is_required_set(),"positional":arg.is_positional(),
        "help":arg.get_long_help().or_else(||arg.get_help()).map(ToString::to_string),
        "environment":arg.get_env().and_then(|s|s.to_str()),"value_names":names,
        "defaults":arg.get_default_values().iter().filter_map(|s|s.to_str()).collect::<Vec<_>>(),
        "values":values.iter().map(|v| v.get_name()).collect::<Vec<_>>(),
        "conflicts":conflicts.iter().map(|a| a.get_id().as_str()).collect::<Vec<_>>(),
        "min_values":arg.get_num_args().map(|n|n.min_values()),
        "max_values":arg.get_num_args().map(|n|n.max_values()).filter(|&max| max!=usize::MAX),
        "repeatable":matches!(arg.get_action(),clap::ArgAction::Append|clap::ArgAction::Count),
    })
}

fn print(entries: &[Value], full: bool) -> io::Result<()> {
    let mut out = io::stdout().lock();
    if full {
        writeln!(
            out,
            "Hearth {}  |  Complete command reference\n\n{}",
            env!("CARGO_PKG_VERSION"),
            guide()
        )?;
    }
    if full {
        writeln!(out, "\nCOMMAND INDEX")?;
        for entry in entries {
            writeln!(out, "  {}", entry["path"].as_str().unwrap())?;
        }
    }
    for entry in entries {
        if full {
            writeln!(out, "\n--- {} ---\n", entry["path"].as_str().unwrap())?;
        }
        writeln!(out, "{}", entry["help"].as_str().unwrap().trim_end())?;
        for arg in entry["arguments"].as_array().unwrap() {
            let conflicts = arg["conflicts"].as_array().unwrap();
            if !conflicts.is_empty() {
                let names = conflicts
                    .iter()
                    .map(|a| a.as_str().unwrap().replace('_', "-"))
                    .collect::<Vec<_>>();
                writeln!(
                    out,
                    "  {} conflicts with {}",
                    arg["id"].as_str().unwrap().replace('_', "-"),
                    names.join(", ")
                )?;
            }
        }
    }
    if full {
        writeln!(out)?;
        crate::manage::write_fields(&mut out, &schema::fields())?;
    }
    out.flush()
}
