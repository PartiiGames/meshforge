//! `meshforge-mcp`: MCP server over stdio. One JSON-RPC message per line on
//! stdin, one reply per line on stdout; logs go to stderr. See docs/mcp.md.
#![forbid(unsafe_code)]

use meshforge_mcp::Server;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn main() {
    if std::env::args().skip(1).any(|a| a == "--version" || a == "-V") {
        println!("meshforge-mcp {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if std::env::args().skip(1).any(|a| a == "--help" || a == "-h") {
        println!("meshforge-mcp: MCP server for meshforge over stdio (JSON-RPC, one message per line).\nAdd it to a client, e.g.: claude mcp add meshforge -- meshforge-mcp\nSee docs/mcp.md.");
        return;
    }
    eprintln!("meshforge-mcp {} ready on stdio", env!("CARGO_PKG_VERSION"));
    let mut server = Server::new();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}})),
            // JSON-RPC batch (protocol 2025-03-26).
            Ok(Value::Array(msgs)) => {
                let r: Vec<Value> = msgs.iter().filter_map(|m| server.handle(m)).collect();
                (!r.is_empty()).then_some(Value::Array(r))
            }
            Ok(msg) => server.handle(&msg),
        };
        if let Some(r) = reply {
            if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
}
