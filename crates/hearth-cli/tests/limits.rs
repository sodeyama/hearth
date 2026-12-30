use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn sample() -> Value {
    json!({
        "version": 1, "provider":"west.example", "requester":"github:requester@east.example",
        "primitive":"rl.rollout", "price_ncu":0.2, "attempts":3,
        "owner":{"recipient":"github:requester@east.example","primitive":"rl.rollout"},
        "operator":{"peer":"east.example","primitive":"rl.rollout","max_open":3,"exposure_ncu":0.4},
        "account":{"delivered_ncu":0,"owed_ncu":0,"written_off_ncu":0,"held":[]}
    })
}

fn run(raw: &[u8], file: bool, expected: i32) -> Value {
    let home = tempfile::tempdir().unwrap();
    let name = "private.json";
    let path = home.path().join(name);
    if file {
        fs::write(&path, raw).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_hearth"))
        .env_clear()
        .env("HOME", home.path())
        .env("HEARTH_IDENTITY", "PRIVATE")
        .current_dir(home.path())
        .args([
            "scope",
            "limits",
            "--input",
            if file { name } else { "-" },
            "--json",
        ])
        .stdin(if file { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(mut input) = child.stdin.take() {
        input.write_all(raw).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(expected));
    assert!(out.stderr.is_empty());
    assert_eq!(
        fs::read_dir(home.path()).unwrap().count(),
        usize::from(file)
    );
    if file {
        assert_eq!(fs::read(path).unwrap(), raw);
    }
    let text = String::from_utf8(out.stdout).unwrap();
    for private in [
        "requester",
        "example",
        "PRIVATE",
        "private.json",
        "owed_ncu",
    ] {
        assert!(!text.contains(private));
    }
    let reply: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(reply["version"], 1);
    if expected != 0 {
        assert_eq!(reply["ok"], false);
        assert!(reply.get("data").is_none());
    } else {
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["data"]["source"], "scenario");
        for key in ["live", "work_access", "reserved", "applied"] {
            assert_eq!(reply["data"][key], false);
        }
    }
    reply["data"].clone()
}

fn check(input: &Value, fit: u32, reason: &str) {
    let report = run(input.to_string().as_bytes(), false, 0);
    assert_eq!(report["fit"], fit);
    assert_eq!(report["attempts"], input["attempts"]);
    assert_eq!(report["reason"], reason);
}

#[test]
fn the_offline_guide_contains_a_runnable_scenario() {
    let help = Command::new(env!("CARGO_BIN_EXE_hearth"))
        .args(["-h", "--json"])
        .env_clear()
        .output()
        .unwrap();
    assert!(help.status.success());
    let catalog: Value = serde_json::from_slice(&help.stdout).unwrap();
    let guide = catalog["data"]["guide"].as_str().unwrap();
    let section = guide.split_once("PROVIDER LIMITS").unwrap().1;
    let start = section.find('{').unwrap();
    let sample = serde_json::Deserializer::from_str(&section[start..])
        .into_iter::<Value>()
        .next()
        .unwrap()
        .unwrap();
    check(&sample, 2, "exposure_limit");
}

#[test]
fn a_provider_checks_consent_and_work_before_testing_credit() {
    let mut v = sample();
    check(&v, 2, "exposure_limit");
    v["owner"] = Value::Null;
    check(&v, 0, "missing_owner");
    v["owner"] = sample()["owner"].clone();
    v["operator"] = Value::Null;
    check(&v, 0, "missing_operator");
    for (row, key, value, reason) in [
        (
            "owner",
            "recipient",
            "github:else@east.example",
            "owner_scope",
        ),
        ("owner", "primitive", "eval.shard", "owner_scope"),
        ("operator", "peer", "different.example", "operator_scope"),
        ("operator", "primitive", "data.synth", "operator_scope"),
    ] {
        let mut v = sample();
        v[row][key] = json!(value);
        check(&v, 0, reason);
    }
    v = sample();
    v["primitive"] = json!("eval.shard");
    check(&v, 0, "unsupported");
}

#[test]
fn omitted_credit_never_permits_repayment_and_existing_limits_survive() {
    let mut v = sample();
    v["operator"]
        .as_object_mut()
        .unwrap()
        .remove("exposure_ncu");
    v["account"]["owed_ncu"] = json!(0.5);
    check(&v, 0, "credit_unset");
    v["operator"]["exposure_ncu"] = json!(0);
    check(&v, 2, "exposure_limit");
    v["account"]["owed_ncu"] = json!(0);
    check(&v, 0, "exposure_limit");
    v["operator"]["exposure_ncu"] = json!(5);
    check(&v, 3, "all_fit");
    v["account"]["held"] = json!([{"price_ncu":0.1,"exposure_ncu":0.3,"max_open":3}]);
    check(&v, 1, "exposure_limit");
    v["account"]["held"][0]["max_open"] = json!(1);
    check(&v, 0, "concurrent_limit");
}

#[test]
fn exact_input_limit_and_no_partial_report_for_bad_data() {
    let mut bytes = sample().to_string().into_bytes();
    bytes.resize(8192, b' ');
    assert_eq!(run(&bytes, false, 0), run(&bytes, true, 0));
    bytes.push(b' ');
    run(&bytes, false, 2);
    run(&bytes, true, 3);
    let duplicate = sample().to_string().replacen('{', "{\"version\":1,", 1);
    run(duplicate.as_bytes(), false, 2);
    for (field, value) in [
        ("version", json!(2)),
        ("operator.max_open", json!(0)),
        ("price_ncu", json!(-1)),
        ("account.written_off_ncu", json!(0.3)),
        ("owner.extra", json!(true)),
        ("provider", json!("east.example")),
        ("requester", json!("unknown")),
        (
            "owner",
            json!(["github:requester@east.example", "rl.rollout"]),
        ),
        ("account.held", json!([[0.1, 2, 0.3]])),
        ("attempts", json!(33)),
        ("attempts", json!(0)),
        ("operator.exposure_ncu", json!(-0.0)),
    ] {
        let mut v = sample();
        if let Some((row, key)) = field.split_once('.') {
            v[row][key] = value;
        } else {
            v[field] = value;
        }
        run(v.to_string().as_bytes(), false, 2);
    }
}
