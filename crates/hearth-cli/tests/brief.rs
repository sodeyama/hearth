use chrono::Utc;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hearth"));
    c.env_clear().env("HEARTH_IDENTITY", "PRIVATE");
    c
}

fn read(path: Option<&Path>, request: Option<Value>, ok: bool) -> Value {
    let mut c = cli();
    c.args(["agent", "--json"]);
    if let Some(p) = path {
        c.arg("--summary").arg(p);
    }
    if request.is_none() {
        c.arg("--brief");
    }
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(q) = request {
        writeln!(child.stdin.take().unwrap(), "{q}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.stderr.is_empty());
    assert_eq!(out.status.success(), ok);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["version"], 1);
    assert_eq!(result["ok"], ok);
    assert!(!result.to_string().contains("PRIVATE"));
    result
}

fn rendered(path: &Path) -> String {
    let result = cli()
        .args(["agent", "--brief", "--summary"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(result.status.success() && result.stderr.is_empty());
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(text.contains("Observed ") && text.contains("Expires "));
    assert!(!text.contains("PRIVATE"));
    for id in ["a", "b", "c", "d"] {
        assert!(!text.contains(&id.repeat(32)));
    }
    text.trim_end().to_string()
}

fn job() -> Value {
    json!({"job_id":"a".repeat(32),"total":4,"verified":1,"open":3,"audited":0,"failed":0,
        "doubtful":0,"closed":false,"cancelled":false,"artifact_ready":false,"next":"wait"})
}

fn export(path: &Path, mut obj: Value, ttl: i64) {
    let now = Utc::now().timestamp();
    obj["version"] = if obj.get("stop").is_some() { 2 } else { 1 }.into();
    obj["observed_at"] = now.into();
    obj["expires_at"] = (now + ttl).into();
    std::fs::write(path, obj.to_string()).unwrap();
}

#[test]
fn a_fixed_read_only_uses_the_granted_observation() {
    assert_eq!(read(None, None, true)["mode"], "off");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("PRIVATE");
    let file = Some(path.as_path());
    let draft = "b".repeat(32);
    let template = "c".repeat(32);
    let offer =
        json!({"proposal":{"draft_id":draft,"template":template,"shards":1,"estimated_ncu":0.5}});
    let counts = json!({"stop":{"reference":"d".repeat(32),"counts":{
        "total":2,"intake_closed":2,"execution_confirmed":1,"exit_unconfirmed":1,
        "interruption_pending":0,"idle":0,"handback_confirmed":1
    }}});
    let mut cases = vec![
        (json!({"job":job()}), json!({"op":"hearth_list_jobs"})),
        (
            offer.clone(),
            json!({"op":"hearth_prepare","template":template}),
        ),
        (counts, json!({"op":"hearth_get_stop"})),
    ];
    for state in ["uncertain", "expired", "rejected", "submitted"] {
        let mut value = json!({"decision":{"draft_id":draft,"state":state}});
        if state == "submitted" {
            value["job"] = job();
        }
        cases.push((value, json!({"op":"hearth_get_draft","draft_id":draft})));
    }
    let messages = [
        "1 of 4 shards verified. 0 audited.",
        "Proposal awaiting owner review. No submission recorded.",
        "Stopped or idle on 1, including 0 idle. Returns confirmed on 1.\nInterruption pending on 0. Exit unconfirmed on 1.",
        "Submission uncertain.",
        "The proposal expired. No submission recorded.",
        "The owner rejected the proposal. No submission recorded.",
        "The owner submitted the proposal.",
    ];
    assert_eq!(cases.len(), messages.len());
    for ((value, request), expected) in cases.into_iter().zip(messages) {
        export(&path, value, 60);
        assert!(rendered(&path).contains(expected));
        let mut regular = read(file, Some(request), true);
        if regular.get("mode").is_none() {
            regular["mode"] = "snapshot".into();
        }
        assert_eq!(read(file, None, true), regular);
        assert_eq!(read(file, None, true), regular);
    }
    export(&path, offer, 0);
    read(file, None, false);
    export(&path, json!({"job":job(),"unknown":"PRIVATE"}), 60);
    read(file, None, false);
}

#[test]
fn the_single_mcp_read_cannot_select_a_scope_or_follow_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("PRIVATE");
    let initial = json!({"job":job()});
    export(&path, initial.clone(), 60);
    let original = std::fs::read(&path).unwrap();
    let expected = read(Some(&path), None, true);
    for modern in [false, true] {
        let mut child = cli()
            .args(["mcp", "--brief", "--summary"])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut call = |method: &str, mut params: Value| {
            if modern {
                params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28"});
            }
            let mut req = json!({"id":1,"jsonrpc":"2.0","method":method,"params":params});
            if method == "notifications/initialized" {
                req.as_object_mut().unwrap().remove("id");
                writeln!(input, "{req}").unwrap();
                return Value::Null;
            }
            writeln!(input, "{req}").unwrap();
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            assert!(!line.contains("PRIVATE"));
            serde_json::from_str(&line).unwrap()
        };
        if !modern {
            call(
                "initialize",
                json!({"protocolVersion":"2025-11-25","clientInfo":{},"capabilities":{}}),
            );
            call("notifications/initialized", json!({}));
        }
        let listed = call("tools/list", json!({}));
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "hearth_brief");
        assert_eq!(tools[0]["inputSchema"]["additionalProperties"], false);
        let valid = json!({"name":"hearth_brief","arguments":{}});
        for extra in [
            json!({"job_id":job()["job_id"]}),
            json!({"op":"hearth_submit"}),
            json!({"file":"PRIVATE"}),
            json!(null),
        ] {
            let bad = json!({"name":"hearth_brief","arguments":extra});
            assert_eq!(call("tools/call", bad)["error"]["code"], -32602);
        }
        for op in [
            "hearth_get_job",
            "hearth_submit",
            "hearth_list_jobs",
            "hearth_capabilities",
        ] {
            assert_eq!(
                call("tools/call", json!({"name":op}))["error"]["code"],
                -32602
            );
        }
        let response = call("tools/call", valid.clone());
        assert_eq!(response["result"]["structuredContent"], expected);
        assert_eq!(response["result"]["content"][0]["text"], rendered(&path));
        let mut changed: Value = serde_json::from_slice(&original).unwrap();
        changed["job"]["verified"] = 2.into();
        changed["job"]["open"] = 2.into();
        std::fs::write(&path, changed.to_string()).unwrap();
        assert_eq!(read(Some(&path), None, true)["jobs"][0]["verified"], 2);
        assert_eq!(call("tools/call", valid.clone())["error"]["code"], -32602);
        std::fs::write(&path, &original).unwrap();
        assert_eq!(call("tools/call", valid)["error"]["code"], -32602);
        assert_eq!(
            call("tools/list", json!({}))["result"]["tools"][0]["name"],
            "hearth_capabilities"
        );
        drop(input);
        assert!(child.wait().unwrap().success());
    }
}
