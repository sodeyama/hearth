use std::io::{self, Write};
use std::process::ExitCode;

use clap::Subcommand;
use hearth_cli::setup::error::Fault;
use hearth_cli::setup::schema::{self, Role};
use serde_json::json;

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(
        subcommand,
        about = "Inspect typed settings for a controller, worker or console."
    )]
    Config(Config),
}

#[derive(Debug, Subcommand)]
pub enum Config {
    #[command(about = "Describe supported settings offline. Omit KEY to list every setting.")]
    Schema {
        key: Option<String>,
        #[arg(long, help = "Restrict to one role.")]
        role: Option<Role>,
        #[arg(long, help = "Write one versioned JSON response.")]
        json: bool,
    },
}

pub fn run(command: Command) -> ExitCode {
    match command {
        Command::Config(Config::Schema { key, role, json }) => describe(key, role, json),
    }
}
fn describe(key: Option<String>, role: Option<Role>, json: bool) -> ExitCode {
    let fields = schema::fields()
        .into_iter()
        .filter(|f| key.as_ref().is_none_or(|k| k == f.key) && role.is_none_or(|r| r == f.role))
        .collect::<Vec<_>>();
    if fields.is_empty() {
        return failure(Fault::Input("key"), json);
    }
    if json {
        return crate::machine::result(json!({"ok":true,"data":{
            "settings":fields,"runtimes":schema::runners()
        }}));
    }
    match write_fields(&mut io::stdout().lock(), &fields) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

pub fn write_fields(w: &mut impl Write, fields: &[schema::Field]) -> io::Result<()> {
    writeln!(
        w,
        "Settings   (null = no default, [] in a key = an entry in the named array)"
    )?;
    for f in fields {
        writeln!(
            w,
            "  {}  {}  default={}  {}  {}{}{}",
            f.key,
            json!(f.kind).as_str().unwrap(),
            f.default,
            f.authority,
            f.activation,
            if f.private { "  private" } else { "" },
            if f.storage_only {
                "  preference only"
            } else {
                ""
            }
        )?;
        writeln!(w, "    {}", f.description)?;
        if f.setter != f.key {
            writeln!(w, "    Set via {}.", f.setter)?;
        }
    }
    writeln!(w, "  Pinned runtimes: {}", schema::runners())
}

pub fn failure(err: Fault, json: bool) -> ExitCode {
    let (status, code, next) = err.code();
    if json {
        let _ = crate::machine::emit(json!({"ok":false,"error":err.object()}));
    } else {
        let detail = if let Fault::Input(field) = err {
            format!(" ({field})")
        } else {
            String::new()
        };
        eprintln!("hearth: {code}{detail}. {}.", next.replace('_', " "));
    }
    ExitCode::from(status)
}
