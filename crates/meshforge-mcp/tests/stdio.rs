//! Spawns the `meshforge-mcp` binary and drives it as an MCP client would:
//! initialize, tools/list, then apply / inspect / preview / export.
//! Content rule: primitives only.

use meshforge_cli::b64;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Client {
    fn start() -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_meshforge-mcp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn meshforge-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Client { child, stdin, stdout, next_id: 1 }
    }

    fn send(&mut self, msg: &Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// Sends a request; returns (reply, reply line length in bytes).
    fn request(&mut self, method: &str, params: Value) -> (Value, usize) {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad reply {line:?}: {e}"));
        assert_eq!(v["jsonrpc"], "2.0");
        assert_eq!(v["id"], id, "{v}");
        (v, line.trim_end().len())
    }

    /// tools/call; returns the result (content, isError).
    fn call(&mut self, tool: &str, args: Value) -> Value {
        let (v, _) = self.request("tools/call", json!({"name": tool, "arguments": args}));
        assert!(v.get("error").is_none(), "{tool}: rpc error {v}");
        v["result"].clone()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text_json(r: &Value, i: usize) -> Value {
    let t = r["content"][i]["text"].as_str().unwrap_or_else(|| panic!("no text at {i}: {r}"));
    serde_json::from_str(t).unwrap_or_else(|e| panic!("text is not JSON ({e}): {t}"))
}

fn ok(r: &Value) -> Value {
    assert!(r.get("isError").is_none(), "tool failed: {r}");
    text_json(r, 0)
}

#[test]
fn full_session_over_stdio() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("mcp-stdio");
    let _ = std::fs::remove_dir_all(&dir);
    let mut c = Client::start();

    // initialize + initialized
    let (init, _) = c.request(
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}),
    );
    let r = &init["result"];
    assert_eq!(r["protocolVersion"], "2025-06-18");
    assert_eq!(r["serverInfo"]["name"], "meshforge");
    assert!(r["capabilities"]["tools"].is_object());
    c.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));

    // tools/list: 4 tools, under the cap
    let (tl, line_bytes) = c.request("tools/list", json!({}));
    let names: Vec<&str> = tl["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["apply", "inspect", "preview", "export"]);
    let result_bytes = tl["result"].to_string().len();
    eprintln!("tools/list: result {result_bytes} bytes (~{} tokens, estimate bytes/4); full reply line {line_bytes} bytes", result_bytes / 4);
    assert!(result_bytes <= meshforge_mcp::TOOLS_LIST_CAP, "tools/list {result_bytes} bytes > cap {}", meshforge_mcp::TOOLS_LIST_CAP);

    // apply: a cube, then bevel its edges (object defaults to the only one)
    let r = ok(&c.call("apply", json!({"commands": {"op":"create_primitive","kind":"cube","name":"box"}})));
    assert_eq!(r["ok"], true);
    assert_eq!(r["result"]["counts"]["faces"], 6);
    let r = ok(&c.call("apply", json!({"commands": [{"op":"bevel","select":{"all":true},"width":0.1,"segments":2}]})));
    assert_eq!(r["ok"], true, "{r}");
    let faces = r["results"][0]["counts"]["faces"].as_u64().unwrap();
    assert!(faces > 6, "bevel added faces: {r}");

    // apply: a failure is isError with a fix hint, and changes nothing
    let fail = c.call("apply", json!({"commands": {"op":"extrude","object":"box","distanse":0.2}}));
    assert_eq!(fail["isError"], true);
    let e = text_json(&fail, 0);
    assert_eq!(e["ok"], false);
    assert!(e["error"]["hint"].as_str().unwrap().contains("distance"), "{e}");
    assert!(!e.to_string().contains("meshforge apply"), "hint names the CLI: {e}");

    // inspect: query and topics
    let q = ok(&c.call("inspect", json!({"query": {"include":["counts","bbox"]}})));
    assert_eq!(q["result"]["query"]["counts"]["faces"].as_u64(), Some(faces));
    let s = ok(&c.call("inspect", json!({})));
    assert_eq!(s["result"]["history"]["undo"], 2, "{s}");
    let t = c.call("inspect", json!({"topic":"bevel"}));
    let txt = t["content"][0]["text"].as_str().unwrap();
    assert!(txt.contains("bevel") && txt.contains("width"), "{txt}");
    let ops = c.call("inspect", json!({"topic":"ops"}));
    eprintln!("inspect topic ops: {} bytes", ops["content"][0]["text"].as_str().unwrap().len());
    assert!(ops["content"][0]["text"].as_str().unwrap().contains("create_primitive"));
    let bad = c.call("inspect", json!({"topic":"bevl"}));
    assert_eq!(bad["isError"], true);

    // preview: a PNG image, 2x2 tiles of 256
    let p = c.call("preview", json!({"wireframe": true}));
    assert!(p.get("isError").is_none(), "{p}");
    assert_eq!(p["content"][0]["type"], "image");
    assert_eq!(p["content"][0]["mimeType"], "image/png");
    let png = b64::decode(p["content"][0]["data"].as_str().unwrap()).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let info = text_json(&p, 1);
    assert!(info["width"].as_u64().unwrap() <= 600, "{info}");
    eprintln!("preview: {info}");
    let bad = c.call("preview", json!({"size": 4096}));
    assert_eq!(bad["isError"], true);

    // export: glb and obj to paths
    let glb_path = dir.join("box.glb");
    let r = ok(&c.call("export", json!({"path": glb_path.to_str().unwrap()})));
    let bytes = std::fs::read(&glb_path).unwrap();
    assert_eq!(&bytes[..4], b"glTF");
    assert_eq!(r["bytes"].as_u64(), Some(bytes.len() as u64));
    let obj_path = dir.join("box.obj");
    ok(&c.call("export", json!({"path": obj_path.to_str().unwrap()})));
    let obj = std::fs::read_to_string(&obj_path).unwrap();
    assert!(obj.lines().any(|l| l.starts_with("f ")));

    // export without a path: a resource link, readable with resources/read
    let r = c.call("export", json!({"format": "glb"}));
    assert_eq!(r["content"][1]["type"], "resource_link", "{r}");
    let uri = r["content"][1]["uri"].as_str().unwrap().to_string();
    let (list, _) = c.request("resources/list", json!({}));
    assert_eq!(list["result"]["resources"][0]["uri"], uri.as_str());
    let (read, _) = c.request("resources/read", json!({"uri": uri}));
    let blob = b64::decode(read["result"]["contents"][0]["blob"].as_str().unwrap()).unwrap();
    assert_eq!(&blob[..4], b"glTF");

    // apply: import from a path, export_glb with a path writes the file
    let out2 = dir.join("copy.glb");
    let r = ok(&c.call(
        "apply",
        json!({"commands": [
            {"op":"import_gltf","path": glb_path.to_str().unwrap(),"name":"copy"},
            {"op":"export_glb","objects":["copy"],"path": out2.to_str().unwrap()}
        ]}),
    ));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["results"][1]["glb_path"], out2.to_str().unwrap());
    assert!(r["results"][1].get("glb_base64").is_none());
    assert_eq!(&std::fs::read(&out2).unwrap()[..4], b"glTF");

    // protocol errors
    let (v, _) = c.request("nope/nothing", json!({}));
    assert_eq!(v["error"]["code"], -32601);
    let (v, _) = c.request("tools/call", json!({"name":"sculpt","arguments":{}}));
    assert_eq!(v["error"]["code"], -32602);
    let (v, _) = c.request("ping", json!({}));
    assert_eq!(v["result"], json!({}));
}

#[test]
fn malformed_line_gets_parse_error_and_server_continues() {
    let mut c = Client::start();
    writeln!(c.stdin, "{{not json").unwrap();
    c.stdin.flush().unwrap();
    let mut line = String::new();
    c.stdout.read_line(&mut line).unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["error"]["code"], -32700);
    let (v, _) = c.request("ping", json!({}));
    assert_eq!(v["result"], json!({}));
}

#[test]
fn batch_that_creates_the_only_object_gets_it_as_default() {
    let mut c = Client::start();
    c.request("initialize", json!({"protocolVersion":"2025-06-18"}));
    let r = ok(&c.call(
        "apply",
        json!({"commands": [
            {"op":"create_primitive","kind":"cube","name":"crate"},
            {"op":"bevel","select":{"all":true},"width":0.05}
        ]}),
    ));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["results"][1]["object"], "crate");
    // Two objects: no default, and the error says what to add.
    let r = c.call(
        "apply",
        json!({"commands": [{"op":"create_primitive","kind":"uv_sphere"},{"op":"extrude","distance":0.1}]}),
    );
    assert_eq!(r["isError"], true);
    let e = text_json(&r, 0);
    assert!(e["error"]["message"].as_str().unwrap().contains("object"), "{e}");
}
