//! `squeal --mcp`: the MCP server as an LLM client sees it (stdio,
//! newline-delimited JSON-RPC). It answers the protocol itself
//! (`initialize`, `tools/list`, `ping`) and forwards each tool call to the
//! running app over its socket (`mcp.rs`), connecting per call, so squeal
//! can start, quit or toggle mcp while the client keeps the shim open.
//! Plain blocking io: no runtime, no window.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "squeal is the user's database client. It exposes some of their \
connections by name; how each is reached (ssh, proxies, secrets) stays in squeal. Start with \
list_connections, then prefer the user's saved queries (list_saved, run_saved) over writing SQL. \
Each connection has an access level the user chose; a refused call means it isn't allowed, \
not that it should be retried another way.";

pub fn run() -> i32 {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let mut client = "unknown".to_string();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } });
                let _ = writeln!(out, "{err}");
                let _ = out.flush();
                continue;
            }
        };
        // Notifications (no id) need no answer.
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let params = msg.get("params").cloned().unwrap_or(json!({}));
        let result = match msg["method"].as_str().unwrap_or("") {
            "initialize" => {
                let info = &params["clientInfo"];
                client = match (info["name"].as_str(), info["version"].as_str()) {
                    (Some(n), Some(v)) => format!("{n} {v}"),
                    (Some(n), None) => n.to_string(),
                    _ => "unknown".into(),
                };
                let asked = params["protocolVersion"].as_str().unwrap_or("");
                let version = VERSIONS
                    .iter()
                    .find(|v| **v == asked)
                    .unwrap_or(&VERSIONS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "squeal", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": super::tools::definitions() })),
            "tools/call" => {
                let tool = params["name"].as_str().unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let (text, is_error) = forward(&client, tool, args);
                Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
            }
            m => Err(json!({ "code": -32601, "message": format!("no method '{m}'") })),
        };
        let reply = match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": e }),
        };
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
    }
    0
}

/// One tool call to the app: its answer's text, and whether it's an error.
fn forward(client: &str, tool: &str, args: Value) -> (String, bool) {
    let off = || {
        (
            "squeal isn't running, or its mcp server is off (the user can turn it on in squeal with :Squeal mcp on)"
                .to_string(),
            true,
        )
    };
    let Ok(mut s) = UnixStream::connect(super::socket_path()) else {
        return off();
    };
    // Generous: the app times calls out itself (`mcp.timeout`).
    let _ = s.set_read_timeout(Some(Duration::from_secs(600)));
    let req = json!({ "client": client, "tool": tool, "arguments": args });
    if writeln!(s, "{req}").is_err() {
        return off();
    }
    let mut line = String::new();
    if BufReader::new(&s).read_line(&mut line).is_err() || line.is_empty() {
        return ("squeal didn't answer".into(), true);
    }
    match serde_json::from_str::<Value>(&line) {
        Ok(v) => (
            v["text"].as_str().unwrap_or("").to_string(),
            v["error"].as_bool().unwrap_or(true),
        ),
        Err(e) => (format!("bad answer from squeal: {e}"), true),
    }
}
