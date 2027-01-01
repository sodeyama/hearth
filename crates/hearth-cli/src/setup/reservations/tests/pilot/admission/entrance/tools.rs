use super::*;

pub(super) fn compare(root: &Path, file: &str, cap: &Value, request: &Value, expected: &Value) {
    let mut args = request.clone();
    let op = args.as_object_mut().unwrap().remove("op").unwrap();
    let other = if file == "summary" {
        "hearth_list_jobs"
    } else {
        "hearth_get_draft"
    };
    let forbidden = if file == "summary" {
        json!({})
    } else {
        json!({"draft_id":"11".repeat(16)})
    };
    for modern in [false, true] {
        let invoke = |id: u32, method: &str, mut params: Value| {
            if modern {
                params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28"});
            }
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        };
        let mut frames = if modern {
            vec![invoke(0, "server/discover", json!({}))]
        } else {
            vec![
                invoke(
                    0,
                    "initialize",
                    json!({
                        "protocolVersion":"2025-11-25",
                        "clientInfo":{"name":"reader","version":"1"},"capabilities":{}
                    }),
                ),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            ]
        };
        frames.extend([
            invoke(1, "tools/list", json!({})),
            invoke(2, "tools/call", json!({"name":"hearth_capabilities"})),
            invoke(3, "tools/call", json!({"name":op,"arguments":args})),
            invoke(4, "tools/call", json!({"name":other,"arguments":forbidden})),
            invoke(5, "tools/call", json!({"name":"hearth_submit"})),
            invoke(6, "tools/call", json!({"name":op,"arguments":args})),
        ]);
        let responses = exchange(root, &["mcp", "--summary", file], frames.iter());
        assert_eq!(responses.len(), 7);
        for (id, r) in responses.iter().enumerate() {
            assert_eq!(r["jsonrpc"], "2.0");
            assert_eq!(r["id"], id);
            if id == 4 || id == 5 {
                assert_eq!(r["error"]["code"], -32602);
                assert!(r.get("result").is_none());
            } else {
                assert!(r.get("error").is_none());
                assert!(r["result"].is_object());
                if modern {
                    assert_eq!(r["result"]["resultType"], "complete");
                }
            }
        }
        let tools = responses[1]["result"]["tools"].as_array().unwrap();
        let names: Vec<_> = tools
            .iter()
            .map(|t| {
                assert_eq!(t["annotations"]["readOnlyHint"], true);
                assert_eq!(t["annotations"]["openWorldHint"], false);
                t["name"].as_str().unwrap()
            })
            .collect();
        assert_eq!(json!(names), cap["tools"]);
        for (id, body) in [(2, cap), (3, expected), (6, expected)] {
            let result = &responses[id]["result"];
            assert_eq!(result["isError"], false);
            assert_eq!(&result["structuredContent"], body);
            let text = result["content"][0]["text"].as_str().unwrap();
            assert_eq!(&serde_json::from_str::<Value>(text).unwrap(), body);
        }
    }
}
