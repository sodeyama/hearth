use std::io::{self, BufRead, Read, Write};
use std::process::ExitCode;

use serde_json::{Value, json};

use super::{MAX_REQUEST, Request, Source, Summary};

const CURRENT: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";

fn server_info() -> Value {
    json!({"name":"hearth","version":env!("CARGO_PKG_VERSION")})
}

pub(super) fn tool(name: &str, description: &str, required: &[&str]) -> Value {
    let mut properties = json!({});
    for param in required {
        properties[param] = json!({"type":"string","pattern":"^[0-9a-f]{32}$"});
    }
    json!({
        "name":name,"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"openWorldHint":false}
    })
}

pub(super) fn job_tools() -> Vec<Value> {
    vec![
        tool(
            "hearth_list_jobs",
            "List explicitly shared snapshots only.",
            &[],
        ),
        tool(
            "hearth_get_job",
            "Read counts and the next action for one shared reference.",
            &["job_id"],
        ),
        tool(
            "hearth_changes",
            "Compare the current summary with a previous cursor.",
            &["job_id", "cursor"],
        ),
    ]
}

fn tools(summary: Option<&Summary>) -> Vec<Value> {
    let mut items = vec![tool(
        "hearth_capabilities",
        "Check the scope granted by the member.",
        &[],
    )];
    if let Some(plan) = summary.and_then(|s| s.planning.as_ref()) {
        items.extend(plan.tools());
        return items;
    }
    if summary.is_some_and(|s| s.stop.is_some()) {
        items.push(tool("hearth_get_stop","Read one historical stop aggregate. Intake alone is not proof of exit. Includes verified idle devices.",&[]));
        return items;
    }
    if summary.is_some_and(|s| s.proposal.is_some()) {
        items.extend([
            tool(
                "hearth_prepare",
                "Return a proposal for one approved template. No submission.",
                &["template"],
            ),
            tool(
                "hearth_get_draft",
                "Read a proposal as of the owner's export.",
                &["draft_id"],
            ),
        ]);
    } else if summary.is_some_and(|s| s.decision.is_some()) {
        items.push(tool(
            "hearth_get_draft",
            "Read the owner's follow-up for this proposal.",
            &["draft_id"],
        ));
    }
    if summary.is_some_and(|s| s.job.is_some()) {
        items.extend(job_tools());
    }
    items
}

fn available(summary: Option<&Summary>, brief: bool) -> Vec<Value> {
    if brief && summary.is_some() {
        vec![tool(
            "hearth_brief",
            "Read the one shared observation. No arguments or writes.",
            &[],
        )]
    } else {
        tools(summary)
    }
}

fn call(params: &Value, summary: Option<&Summary>, brief: bool) -> Result<Value, i32> {
    if params.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !matches!(k.as_str(), "name" | "arguments" | "_meta"))
    }) {
        return Err(-32602);
    }
    let name = params["name"].as_str().ok_or(-32602)?;
    if !available(summary, brief).iter().any(|t| t["name"] == name) {
        return Err(-32602);
    }
    let mut args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() || args.get("op").is_some() {
        return Err(-32602);
    }
    let response = if name == "hearth_brief" {
        if args != json!({}) {
            return Err(-32602);
        }
        super::brief::read(summary)
    } else {
        args["op"] = name.into();
        let op: Request = serde_json::from_value(args).map_err(|_| -32602)?;
        op.respond(summary)
    };
    let mut body = response.unwrap_or_else(|e| json!({"ok":false,"error":e.code()}));
    body["version"] = 1.into();
    let text = if name == "hearth_brief" && body["ok"] == true {
        super::brief::text(&body).ok_or(-32602)?
    } else {
        body.to_string()
    };
    Ok(json!({
        "content":[{"type":"text","text":text}],
        "structuredContent":body,"isError":body["ok"]!=true
    }))
}

#[derive(Default, PartialEq)]
enum Stage {
    #[default]
    New,
    Starting,
    Ready,
}

struct Server {
    source: Source,
    scope: Option<(String, i64)>,
    stage: Stage,
}

impl Server {
    fn new(source: Source) -> Self {
        let scope = source
            .snapshot()
            .ok()
            .flatten()
            .map(|s| (source.grant(&s), s.expires_at));
        Self {
            source,
            scope,
            stage: Stage::New,
        }
    }

    fn authorized(&mut self) -> Option<Summary> {
        let (id, expiry) = self.scope.as_ref()?;
        let current = self
            .source
            .snapshot()
            .ok()
            .flatten()
            .filter(|s| self.source.grant(s) == *id && s.expires_at == *expiry);
        if current.is_none() {
            self.scope = None;
        }
        current
    }

    fn dispatch(&mut self, method: &str, params: &Value, modern: bool) -> Result<Value, i32> {
        match method {
            "ping" => Ok(json!({})),
            "initialize" if !modern && self.stage == Stage::New => {
                params["protocolVersion"].as_str().ok_or(-32602)?;
                if !params["clientInfo"].is_object() || !params["capabilities"].is_object() {
                    return Err(-32602);
                }
                self.stage = Stage::Starting;
                Ok(
                    json!({"protocolVersion":LEGACY,"serverInfo":server_info(),"capabilities":{"tools":{}}}),
                )
            }
            "server/discover" if modern => Ok(json!({
                "supportedVersions":[CURRENT,LEGACY],"capabilities":{"tools":{}},
                "_meta":{"io.modelcontextprotocol/serverInfo":server_info()},
                "ttlMs":0,"cacheScope":"private"
            })),
            _ if !modern && self.stage != Stage::Ready => Err(-32600),
            "tools/list" if params.get("cursor").is_none() => {
                let mut result =
                    json!({"tools":available(self.authorized().as_ref(), self.source.brief)});
                if modern {
                    result["ttlMs"] = 0.into();
                    result["cacheScope"] = "private".into();
                }
                Ok(result)
            }
            "tools/list" => Err(-32602),
            "tools/call" => call(params, self.authorized().as_ref(), self.source.brief),
            _ => Err(-32601),
        }
    }

    fn answer(&mut self, line: &[u8]) -> Option<Value> {
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            return Some(error(&Value::Null, -32700));
        };
        if message["jsonrpc"] != "2.0" || !message["method"].is_string() {
            return Some(error(&Value::Null, -32600));
        }
        let method = message["method"].as_str()?;
        let Some(id) = message.get("id") else {
            if method == "notifications/initialized" && self.stage == Stage::Starting {
                self.stage = Stage::Ready;
            }
            return None;
        };
        if !id.is_i64() && id.as_str().is_none_or(|s| s.len() > 128) {
            return Some(error(&Value::Null, -32600));
        }
        let empty = json!({});
        let params = message.get("params").unwrap_or(&empty);
        if !params.is_object() {
            return Some(error(id, -32602));
        }
        let version = params["_meta"].get(VERSION);
        if let Some(value) = version
            && value != CURRENT
        {
            let Some(requested) = value
                .as_str()
                .filter(|v| v.len() == 10 && v.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
            else {
                return Some(error(id, -32602));
            };
            let mut e = error(id, -32022);
            e["error"]["data"] = json!({"requested":requested,"supported":[CURRENT,LEGACY]});
            return Some(e);
        }
        let modern = version.is_some();
        let mut result = match self.dispatch(method, params, modern) {
            Ok(result) => result,
            Err(code) => return Some(error(id, code)),
        };
        if modern {
            result["resultType"] = "complete".into();
        }
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }

    fn serve(&mut self, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
        let mut line = Vec::new();
        for _ in 0..1024 {
            line.clear();
            let n = (&mut input)
                .take(MAX_REQUEST + 1)
                .read_until(b'\n', &mut line)?;
            if n == 0 {
                break;
            }
            if n as u64 > MAX_REQUEST {
                writeln!(output, "{}", error(&Value::Null, -32600))?;
                output.flush()?;
                break;
            }
            if let Some(reply) = self.answer(&line) {
                writeln!(output, "{reply}")?;
                output.flush()?;
            }
        }
        Ok(())
    }
}

fn error(id: &Value, code: i32) -> Value {
    let message = match code {
        -32700 => "Parse error",
        -32601 => "Method not found",
        -32602 => "Invalid params",
        -32022 => "Unsupported protocol version",
        _ => "Invalid request",
    };
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub fn run(opts: Source) -> ExitCode {
    let mut server = Server::new(opts);
    match server.serve(io::stdin().lock(), io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_tools_disappear_if_the_observation_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counts.json");
        let now = chrono::Utc::now().timestamp();
        let value = json!({"version":2,"observed_at":now,"expires_at":now+60,
            "stop":{"reference":"a".repeat(32),"counts":{
            "total":2,"intake_closed":2,"execution_confirmed":1,"exit_unconfirmed":1,
            "interruption_pending":0,"idle":0,"handback_confirmed":1
        }}});
        std::fs::write(&path, value.to_string()).unwrap();
        let mut server = Server::new(Source {
            brief: false,
            summary: Some(path.clone()),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            socket: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            owner_uid: None,
        });
        let current = server.authorized().unwrap();
        let list = tools(Some(&current));
        assert_eq!(list.len(), 2);
        assert_eq!(list[1]["name"], "hearth_get_stop");
        let get = json!({"name":"hearth_get_stop","arguments":{}});
        let call_result = call(&get, Some(&current), false).unwrap();
        assert_eq!(
            call_result["structuredContent"]["stop_counts"],
            value["stop"]["counts"]
        );
        assert!(call(&json!({"name":"hearth_list_jobs"}), Some(&current), false).is_err());
        assert!(
            call(
                &json!({"name":"hearth_get_stop","arguments":{"id":"x"}}),
                Some(&current),
                false
            )
            .is_err()
        );
        let mut changed = value.clone();
        changed["stop"]["counts"]["handback_confirmed"] = 0.into();
        std::fs::write(&path, changed.to_string()).unwrap();
        assert!(Summary::read(&path).is_ok());
        assert!(server.authorized().is_none());
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(call(&get, server.authorized().as_ref(), false).is_err());
    }

    #[test]
    fn bound_a_session_to_the_first_grant_and_observe_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("share.json");
        let now = chrono::Utc::now().timestamp();
        let id = "a".repeat(32);
        let mut summary = json!({
            "version":1,"observed_at":now,"expires_at":now+60,
            "job":{"job_id":id,"total":4,"verified":1,"open":3,"audited":0,"failed":0,
            "doubtful":0,"closed":false,"cancelled":false,"artifact_ready":false,"next":"wait"}
        });
        std::fs::write(&path, summary.to_string()).unwrap();
        let mut server = Server::new(Source {
            brief: false,
            summary: Some(path.clone()),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            socket: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            owner_uid: None,
        });
        let req = json!({"name":"hearth_get_job","arguments":{"job_id":id}});
        let result = call(&req, server.authorized().as_ref(), false).unwrap();
        assert_eq!(result["structuredContent"]["job"]["verified"], 1);
        std::fs::remove_file(&path).unwrap();
        assert!(call(&req, server.authorized().as_ref(), false).is_err());
        summary["job"]["job_id"] = "b".repeat(32).into();
        std::fs::write(&path, summary.to_string()).unwrap();
        assert!(server.authorized().is_none());
    }
}
