use serde_json::Value;
use std::process::{Command, Stdio};
use tempfile::tempdir;

fn read(args: &[&str], with_env: bool) -> String {
    let tmp = tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hearth"));
    cmd.env_clear()
        .args(args)
        .current_dir(tmp.path())
        .stdin(Stdio::null());
    if with_env {
        for name in ["HEARTH_IDENTITY", "HEARTH_BROKER", "HEARTH_INBOX", "HOME"] {
            cmd.env(name, "PRIVATE_VALUE");
        }
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    assert!(out.stderr.is_empty());
    assert!(tmp.path().read_dir().unwrap().next().is_none());
    let body = String::from_utf8(out.stdout).unwrap();
    assert!(!body.contains("PRIVATE_VALUE") && !body.contains('\x1b'));
    body
}

#[test]
fn one_offline_reference_covers_both_programs() {
    let plain = read(&["-h"], false);
    assert_eq!(plain, read(&["--help"], true));
    assert_eq!(plain, read(&["help"], false));
    let raw = read(&["-h", "--json"], true);
    assert_eq!(raw, read(&["--json", "--help"], false));
    let obj: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(obj["version"], 1);
    assert_eq!(obj["ok"], true);
    let caps = &obj["data"]["capabilities"];
    assert_eq!(caps["membership_application_version"], 1);
    assert_eq!(caps["host_observation_version"], 1);
    assert_eq!(caps["audit_pool_version"], 1);
    assert_eq!(caps["offline_introduction_version"], 1);
    assert_eq!(caps["introduced_work"], false);
    assert_eq!(caps["managed_intake"], false);
    let paths = obj["data"]["commands"].as_array().unwrap();
    for item in paths {
        let path = item["path"].as_str().unwrap();
        assert!(plain.contains(&format!("--- {path} ---")));
        assert!(plain.contains(item["help"].as_str().unwrap().trim_end()));
    }
    for name in [
        "hearth status",
        "hearth managed host-check",
        "hearthd peer audit-pool",
        "hearth join plan",
        "hearth join sign",
        "hearth join verify",
        "hearthd member audience",
        "hearthd member decide",
        "hearthd invite review",
        "hearthd invite end",
        "hearthd invite show",
        "hearth operator audience",
        "hearth operator member-review",
        "hearth operator member-decide",
        "hearth operator propose",
        "hearth operator approve",
        "hearth operator exchange",
        "hearth operator end",
        "hearth operator show",
        "hearth handoff",
        "hearthd peer key",
        "hearthd publication confirm",
    ] {
        assert!(paths.iter().any(|c| c["path"] == name));
    }
    assert!(plain.contains("HEARTH_BROKER"));
    assert!(plain.contains("brew install"));
}
#[test]
fn focused_help_does_not_run_a_command_or_leak_environment() {
    let txt = read(&["tui", "-h"], true);
    assert!(txt.contains("HEARTH_INBOX") && !txt.contains("hearthd worker"));
    assert_eq!(txt, read(&["help", "tui"], false));
    let cmd: Value =
        serde_json::from_str(&read(&["help", "hearthd", "peer", "key", "--json"], false)).unwrap();
    assert_eq!(cmd["data"]["commands"][0]["path"], "hearthd peer key");
    let focused = read(&["status", "--help", "--json"], true);
    assert!(focused.contains("HEARTH_IDENTITY"));
}
#[test]
fn the_offline_upgrade_target_matches_a_new_guild() {
    let catalog: Value = serde_json::from_str(&read(&["-h", "--json"], true)).unwrap();
    let plain = read(&["-h"], false);
    let tmp = tempdir().unwrap();
    let file = tmp.path().join("guild.toml");
    std::fs::write(
        &file,
        "domain = 'upgrade.example'\ndata_dir = 'state'\napproved_runtimes = []\n",
    )
    .unwrap();
    let config = hearth_daemon::GuildConfig::load(&file).unwrap();
    drop(hearth_daemon::Broker::open(config).unwrap());
    let db = rusqlite::Connection::open_with_flags(
        tmp.path().join("state/guild.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let actual: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let data = &catalog["data"];
    assert_eq!(data["capabilities"]["guild_schema_version"], actual);
    let upgrade =
        format!("updates the database to schema {actual} even with device control disabled.");
    assert!(data["guide"].as_str().unwrap().contains(&upgrade));
    assert!(plain.contains(&upgrade));
}

#[test]
fn schema_is_available_without_a_profile() {
    let catalog: Value = serde_json::from_str(&read(&["--help", "--json"], true)).unwrap();
    let schema: Value =
        serde_json::from_str(&read(&["config", "schema", "--json"], false)).unwrap();
    let fields = &schema["data"]["settings"];
    assert_eq!(catalog["data"]["settings"], *fields);
    for field in fields.as_array().unwrap() {
        let setter = &field["setter"];
        assert_eq!(field["reset"]["key"], *setter);
        assert_eq!(field["verify"]["key"], *setter);
        assert_eq!(field["delegable"], field["delegation"].is_object());
        assert!(field["precedence"].is_array() && field["platforms"].is_array());
        assert!(field["gate"].is_string() && field["approval"].is_string());
        if field["key"] != *setter {
            assert_eq!(field["assignment"], "replace_array");
        }
        if *setter == "controller.peers" {
            assert_eq!(field["approval"], "on_change");
            assert_eq!(field["transfer"]["local_required"], true);
        }
    }
    let text = read(&["-h"], true);
    for field in fields.as_array().unwrap() {
        assert!(text.contains(field["key"].as_str().unwrap()));
    }
    let by_key = |key: &str| {
        fields
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == key)
            .unwrap()
    };
    for f in fields.as_array().unwrap() {
        assert!(f["nullable"].is_boolean());
        assert!(f["constraints"].is_object());
        if f["type"] == "integer" {
            assert!(f["unit"].is_string());
            let rules = &f["constraints"];
            let min = rules["minimum"].as_u64().unwrap();
            let max = rules["maximum"].as_u64().unwrap();
            if let Some(default) = f["default"].as_u64() {
                assert!((min..=max).contains(&default));
            }
        }
    }
    assert_eq!(by_key("controller.peers[].broker")["nullable"], true);
    assert_eq!(by_key("worker.label")["nullable"], false);
    assert_eq!(
        by_key("console.refresh_secs")["constraints"]["maximum"],
        300
    );
    assert_eq!(by_key("worker.memory_budget_mib")["unit"], "MiB");
    assert_eq!(
        by_key("worker.thermal_stop")["constraints"]["enum"],
        serde_json::json!(["fair", "serious"])
    );
    assert_eq!(
        by_key("controller.policy.max_dataset_bytes")["constraints"]["maximum"],
        u64::MAX
    );
    assert!(text.contains("Limits (MiB)"));
    let filtered = read(&["config", "schema", "--role", "worker"], true);
    assert!(filtered.contains("worker.runtimes[].runner"));
    assert!(!filtered.contains("controller.listen"));
}

#[test]
fn an_assistant_can_find_examples_types_and_scopes_without_executing_setup() {
    let output = read(&["-h", "--json"], true);
    let catalog: Value = serde_json::from_str(&output).unwrap();
    let data = &catalog["data"];
    let guide = data["guide"].as_str().unwrap();
    for name in [
        "setup plan",
        "setup apply",
        "config validate",
        "config diff",
        "doctor",
        "access grant",
        "access serve",
    ] {
        assert!(guide.contains(&format!("hearth {name}")), "missing {name}");
    }
    assert_eq!(data["capabilities"]["managed_intake"], false);
    let plain = read(&["-h"], false);
    assert!(plain.contains("COMMAND INDEX"));
    assert!(plain.contains(guide));
    for entry in data["commands"].as_array().unwrap() {
        for arg in entry["arguments"].as_array().unwrap() {
            assert!(arg["value_type"].is_string());
        }
    }
    let help = read(&["help", "setup", "plan"], true);
    assert_eq!(help, read(&["setup", "plan", "-h"], false));
    assert!(help.contains("--if-revision") && help.contains("--profile"));
    let plan: Value =
        serde_json::from_str(&read(&["help", "setup", "plan", "--json"], true)).unwrap();
    let args = plan["data"]["commands"][0]["arguments"].as_array().unwrap();
    for (name, typ) in [
        ("role", "enum"),
        ("if-revision", "integer"),
        ("out", "path"),
        ("json", "flag"),
    ] {
        assert!(
            args.iter()
                .any(|arg| arg["long"] == name && arg["value_type"] == typ),
            "{name}"
        );
    }
}
#[test]
fn setup_discovery_exposes_only_known_paths_and_typed_errors() {
    use hearth_cli::setup::error::Fault;
    let full: Value = serde_json::from_str(&read(&["-h", "--json"], false)).unwrap();
    let short = read(&["help", "setup", "--json"], true);
    assert_eq!(short, read(&["setup", "-h", "--json"], false));
    assert!(short.len() < 8192);
    let part: Value = serde_json::from_str(&short).unwrap();
    let setup = &part["data"]["setup"];
    assert_eq!(setup, &full["data"]["setup"]);
    assert_eq!(setup["version"], 1);
    assert_eq!(setup["intake"], "off");
    assert_eq!(setup["approval"]["automatic"], false);
    assert_eq!(setup["approval"]["command"], "hearth approve");
    for path in setup["commands"]
        .as_object()
        .unwrap()
        .values()
        .chain([&setup["approval"]["command"]])
    {
        let entry = full["data"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| &c["path"] == path)
            .unwrap();
        assert!(
            entry["arguments"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["long"] == "json")
        );
    }
    let errors = setup["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 6);
    for (index, fault) in [
        Fault::Input("plan"),
        Fault::Unavailable,
        Fault::Offline,
        Fault::InvalidResponse,
        Fault::Conflict,
        Fault::Approval,
    ]
    .into_iter()
    .enumerate()
    {
        let reply = fault.object();
        let meta = &errors[index];
        assert_eq!(meta["exit"], index + 2);
        assert_eq!(meta["code"], reply["code"]);
        assert_eq!(meta["next_action"], reply["next_action"]);
        assert_eq!(reply["retryable"], false);
    }
    assert!(part["data"].get("settings").is_none());
    assert!(part["data"].get("guide").is_none());
}
