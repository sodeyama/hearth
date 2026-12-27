use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn session(lines: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_hearth"))
        .arg("mcp")
        .env("HEARTH_IDENTITY", "PRIVATE")
        .env("HEARTH_BROKER", "PRIVATE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for line in lines {
        writeln!(stdin, "{line}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success() && output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("PRIVATE"));
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn standard_io_runs_without_a_key_and_never_echoes_tool_input() {
    let request = |id: i32, method: &str, params: Value| json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    let responses = session(&[
        request(0, "tools/list", json!({})),
        request(
            1,
            "initialize",
            json!({"protocolVersion":"2025-11-25","clientInfo":{"name":"test","version":"1"},"capabilities":{}}),
        ),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        request(2, "tools/list", json!({})),
        request(
            3,
            "tools/call",
            json!({"name":"hearth_capabilities","arguments":{}}),
        ),
        request(
            4,
            "tools/call",
            json!({"name":"hearth_submit","arguments":{"path":"PRIVATE"}}),
        ),
        request(
            5,
            "tools/call",
            json!({"name":"hearth_capabilities","arguments":{"op":"PRIVATE"}}),
        ),
        request(6, "PRIVATE", json!({})),
    ]);
    assert_eq!(responses.len(), 7);
    assert_eq!(responses[0]["error"]["code"], -32600);
    assert_eq!(responses[1]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(responses[2]["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(responses[3]["result"]["structuredContent"]["mode"], "off");
    for index in [4, 5, 6] {
        assert!(responses[index]["error"].is_object());
    }
}

#[test]
fn requests_with_a_protocol_version_discover_the_server_without_a_handshake() {
    let request = |id: &str, method: &str, version: &str| {
        json!({
            "jsonrpc":"2.0","id":id,"method":method,"params":{"_meta":{
                "io.modelcontextprotocol/protocolVersion":version,
                "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"},
                "io.modelcontextprotocol/clientCapabilities":{},
            }}
        })
    };
    let responses = session(&[
        request("one", "server/discover", "2026-07-28"),
        request("two", "tools/list", "2026-07-28"),
        request("three", "server/discover", "1900-01-01"),
    ]);
    assert_eq!(responses[0]["result"]["capabilities"]["tools"], json!({}));
    assert_eq!(responses[1]["result"]["resultType"], "complete");
    assert_eq!(responses[2]["error"]["code"], -32022);
}
