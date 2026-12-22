//! Integration tests for forlite-mcp: stdio JSON-RPC client + local mock HTTP
//! server, state switching/stale handling, audit log, and harness config merge.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

// ---------------- temp helpers ----------------

static SEQ: AtomicU64 = AtomicU64::new(0);

fn tmpdir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!(
        "forlite_formcp_{}_{}_{}",
        tag,
        std::process::id(),
        n
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write_state(
    state_file: &Path,
    port: u16,
    token: &str,
    pid: u32,
    case_id: &str,
    case_path: &Path,
) {
    let v = json!({
        "schema_version": 1,
        "port": port,
        "token": token,
        "pid": pid,
        "case_id": case_id,
        "case_path": case_path.to_string_lossy(),
        "opened_at": 1000,
        "updated_at": 2000,
    });
    if let Some(parent) = state_file.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(state_file, serde_json::to_string_pretty(&v).unwrap()).unwrap();
}

// ---------------- mock HTTP server ----------------

#[derive(Debug, Clone)]
struct Recorded {
    method: String,
    target: String,
    body: String,
    auth_ok: bool,
}

struct MockServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Recorded>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(id: &str, expected_token: &str, case_path: &Path, triage_ready: bool) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let requests: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let reqs = requests.clone();
        let stop2 = stop.clone();
        let id = id.to_string();
        let token = expected_token.to_string();
        let case_path = case_path.to_string_lossy().to_string();
        let handle = thread::spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_conn(stream, &id, &token, &case_path, triage_ready, &reqs);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(4));
                    }
                    Err(_) => break,
                }
            }
        });
        MockServer {
            addr,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn reqs(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_conn(
    mut stream: TcpStream,
    id: &str,
    expected_token: &str,
    case_path: &str,
    triage_ready: bool,
    reqs: &Arc<Mutex<Vec<Recorded>>>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 64 * 1024 {
            return Ok(());
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let path = target.split('?').next().unwrap_or("").to_string();
    let query = target
        .split_once('?')
        .map(|(_, q)| q.to_string())
        .unwrap_or_default();
    let mut content_len = 0usize;
    let mut auth_ok = false;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
            if k.eq_ignore_ascii_case("x-forlite-token") && v.trim() == expected_token {
                auth_ok = true;
            }
        }
    }
    while buf.len() < header_end + content_len {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body = String::from_utf8_lossy(&buf[header_end..buf.len().min(header_end + content_len)])
        .to_string();
    reqs.lock().unwrap().push(Recorded {
        method: method.clone(),
        target: target.clone(),
        body: body.clone(),
        auth_ok,
    });

    let (status, resp): (u16, Value) = if path.starts_with("/api/") && !auth_ok {
        (401, json!({"code": "UNAUTHENTICATED", "message": "invalid token"}))
    } else if path == "/api/mcp/state" {
        (
            200,
            json!({
                "version": "0.1.0",
                "schema_version": 1,
                "case_id": id,
                "case_title": format!("Mock {id}"),
                "case_path": case_path,
                "indexing": false,
                "counts": {"sources": 1, "volumes": 1, "nodes": 2, "files": 1, "dirs": 1, "deleted": 0},
                "sources": [{
                    "id": 1,
                    "path": "/mock.img",
                    "format": "raw",
                    "state": "ready",
                    "volumes": [{
                        "id": 1, "idx": 0, "label": "MOCK", "fs_type": "raw",
                        "locked": false, "files": 1, "dirs": 0, "deleted": 0
                    }]
                }]
            }),
        )
    } else if path == "/api/mcp/overview" {
        (
            200,
            json!({
                "totals": {"sources": 1, "volumes": 1, "files": 1, "dirs": 1, "entries": 2, "locked_volumes": 0},
                "locked_volumes": [],
                "top_largest": [{"path": "/should-not-appear-in-summary"}]
            }),
        )
    } else if path == "/api/mcp/annotations" {
        if query.contains("kind=note") {
            (
                200,
                json!({"items": [{"id": 1, "node_id": 1, "body": "mock note"}], "returned": 1, "truncated": false}),
            )
        } else {
            (
                200,
                json!({"items": [{"id": 1, "node_id": 1, "label": "mocktag"}], "returned": 1, "truncated": false}),
            )
        }
    } else if path == "/api/mcp/triage/latest" {
        if triage_ready {
            (
                200,
                json!({"counts": {"flags": 0}, "top": {"flags": []}, "notes": []}),
            )
        } else {
            (
                409,
                json!({"code": "NO_TRIAGE", "message": "no triage has been run yet"}),
            )
        }
    } else if path == "/api/mcp/file" {
        (
            200,
            json!({
                "volume_id": 1,
                "path": "/mock/hello.txt",
                "size": 5,
                "mode": "text",
                "offset": 0,
                "data": "hello",
                "truncated": false,
                "echo_query": query,
                "mock_id": id
            }),
        )
    } else if path == "/api/mcp/triage" {
        (
            200,
            json!({"counts": {"flags": 0}, "top": {"flags": []}, "notes": [], "mock_id": id}),
        )
    } else if path == "/api/mcp/grep" {
        (
            200,
            json!({"items": [], "returned": 0, "truncated": false, "timed_out": false, "mock_id": id}),
        )
    } else if path == "/api/tags" {
        (
            200,
            json!({"id": 11, "node_id": 1, "label": "mocktag", "mock_id": id}),
        )
    } else if path == "/api/notes" {
        (
            200,
            json!({"id": 12, "node_id": 1, "body": "note", "mock_id": id}),
        )
    } else {
        (
            200,
            json!({
                "items": [],
                "returned": 0,
                "truncated": false,
                "echo": {"method": method, "path": path, "query": query},
                "mock_id": id
            }),
        )
    };

    let status_text = match status {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Error",
    };
    let payload = resp.to_string();
    let out = format!(
        "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    stream.write_all(out.as_bytes())?;
    stream.flush()
}

// ---------------- stdio MCP client ----------------

struct McpClient {
    child: Child,
    stdin: ChildStdin,
    rx: mpsc::Receiver<String>,
    next_id: u64,
}

impl McpClient {
    fn spawn(args: &[&str], envs: &[(&str, &str)]) -> McpClient {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_forlite-mcp"));
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn forlite-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        McpClient {
            child,
            stdin,
            rx,
            next_id: 0,
        }
    }

    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timeout waiting for `{method}` response");
            let line = match self.rx.recv_timeout(remaining) {
                Ok(l) => l,
                Err(e) => panic!("no response for `{method}`: {e}"),
            };
            if line.trim().is_empty() {
                continue;
            }
            let v: Value = serde_json::from_str(&line)
                .unwrap_or_else(|e| panic!("invalid JSON line `{line}`: {e}"));
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                return v;
            }
        }
    }

    fn init(&mut self) -> Value {
        let r = self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "forlite-test", "version": "1"}
            }),
        );
        assert!(r.get("error").is_none(), "initialize failed: {r}");
        self.notify("notifications/initialized", json!({}));
        r
    }

    fn call_tool_raw(&mut self, name: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        assert!(r.get("error").is_none(), "unexpected protocol error: {r}");
        r["result"].clone()
    }

    fn tool_call(&mut self, name: &str, args: Value) -> (bool, Value) {
        let res = self.call_tool_raw(name, args);
        let is_err = res["isError"].as_bool().unwrap_or(false);
        let content = res["content"].as_array().unwrap();
        assert_eq!(content.len(), 1, "tool result must be one text item: {res}");
        assert_eq!(content[0]["type"], json!("text"));
        assert!(
            res.get("structuredContent").is_none(),
            "structuredContent must not duplicate the payload: {res}"
        );
        let txt = content[0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(txt)
            .unwrap_or_else(|e| panic!("tool output is not JSON ({e}): {txt}"));
        (is_err, parsed)
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------- tests ----------------

#[test]
fn mcp_stdio_contract_state_switch_stale_and_audit() {
    let dir = tmpdir("stdio");
    let dir_a = dir.join("case-a");
    let dir_b = dir.join("case-b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let case_a = dir_a.join("case.db");
    let case_b = dir_b.join("case.db");
    fs::write(&case_a, b"mock-case-a").unwrap();
    fs::write(&case_b, b"mock-case-b").unwrap();

    let token_a = "tok-a-secret";
    let token_b = "tok-b-secret";
    let mock_a = MockServer::start("case-a", token_a, &case_a, false);
    let mock_b = MockServer::start("case-b", token_b, &case_b, false);

    let state_file = dir.join("state").join("active.json");
    write_state(&state_file, mock_a.addr.port(), token_a, std::process::id(), "case-a", &case_a);

    // Use FORLITE_STATE_FILE env (no CLI args).
    let mut c = McpClient::spawn(&[], &[("FORLITE_STATE_FILE", state_file.to_str().unwrap())]);
    let init = c.init();
    assert_eq!(init["result"]["serverInfo"]["name"], json!("forlite-mcp"));
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(init["result"]["capabilities"]["resources"].is_object());
    assert!(init["result"]["capabilities"]["prompts"].is_object());
    assert!(init["result"]["instructions"].as_str().unwrap().contains("case_state"));

    // 13 tools with correct annotations.
    let tools_res = c.request("tools/list", json!({}));
    let tools = tools_res["result"]["tools"].as_array().unwrap();
    let want = [
        "case_state",
        "get_overview",
        "list_tree",
        "search",
        "read_file",
        "timeline",
        "run_triage",
        "triage_findings",
        "grep_raw",
        "list_artifacts",
        "list_annotations",
        "add_tag",
        "add_note",
    ];
    let names: Vec<String> = tools.iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(tools.len(), 13);
    for w in want {
        assert!(names.contains(&w.to_string()), "missing tool {w}");
    }
    for t in tools {
        let name = t["name"].as_str().unwrap();
        let a = &t["annotations"];
        if name == "add_tag" {
            assert_eq!(a["readOnlyHint"], json!(false));
            assert_eq!(a["destructiveHint"], json!(false));
            assert_eq!(a["idempotentHint"], json!(true));
            assert_eq!(a["openWorldHint"], json!(false));
        } else if name == "add_note" {
            assert_eq!(a["readOnlyHint"], json!(false));
            assert_eq!(a["destructiveHint"], json!(false));
            assert_eq!(a["idempotentHint"], json!(false));
            assert_eq!(a["openWorldHint"], json!(false));
        } else {
            assert_eq!(a["readOnlyHint"], json!(true), "{name}");
            assert_eq!(a["destructiveHint"], json!(false), "{name}");
            assert_eq!(a["idempotentHint"], json!(true), "{name}");
            assert_eq!(a["openWorldHint"], json!(false), "{name}");
        }
        assert!(t.get("inputSchema").is_some());
    }

    // Resources list (3) and prompts list (3).
    let res_list = c.request("resources/list", json!({}));
    let uris: Vec<String> = res_list["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(uris.len(), 3);
    for u in ["forlite://case/summary", "forlite://case/triage/latest", "forlite://case/notes"] {
        assert!(uris.contains(&u.to_string()), "missing resource {u}");
    }
    let prompt_list = c.request("prompts/list", json!({}));
    let pnames: Vec<String> = prompt_list["result"]["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(pnames.len(), 3);
    for p in ["triage_case", "timeline_summary", "artifact_review"] {
        assert!(pnames.contains(&p.to_string()), "missing prompt {p}");
    }
    let prompt = c.request("prompts/get", json!({"name": "triage_case"}));
    let msgs = prompt["result"]["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["role"], json!("user"));
    let prompt_text = msgs[0]["content"]["text"].as_str().unwrap();
    assert!(prompt_text.contains("case_state"));
    assert!(!prompt_text.contains("case-a"), "prompt must not embed case data");
    let unknown_prompt = c.request("prompts/get", json!({"name": "nope"}));
    assert!(unknown_prompt.get("error").is_some());

    // case_state -> mock A, one JSON text, no structuredContent.
    let (is_err, v) = c.tool_call("case_state", json!({}));
    assert!(!is_err, "case_state error: {v}");
    assert_eq!(v["case_id"], json!("case-a"));
    assert_eq!(v["counts"]["files"], json!(1));
    let reqs_a = mock_a.reqs();
    assert!(reqs_a.iter().any(|r| r.target == "/api/mcp/state" && r.auth_ok));
    for r in &reqs_a {
        assert!(!r.target.contains("token="), "token must not be in query: {}", r.target);
    }

    // Unknown/extra argument rejected before HTTP; case_id parameter is not allowed.
    let before = mock_a.reqs().len();
    let (is_err, v) = c.tool_call("case_state", json!({"case_id": "case-a"}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("INVALID_ARGUMENT"));
    let (is_err, v) = c.tool_call("list_tree", json!({}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("INVALID_ARGUMENT"));
    let (is_err, v) = c.tool_call("grep_raw", json!({}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("INVALID_ARGUMENT"));
    let (is_err, v) = c.tool_call("list_tree", json!({"volume_id": "one"}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("INVALID_ARGUMENT"));
    assert_eq!(mock_a.reqs().len(), before, "invalid args must not call HTTP");

    // Unknown tool -> protocol error.
    let r = c.request("tools/call", json!({"name": "delete_note", "arguments": {}}));
    assert!(r.get("error").is_some(), "unknown tool must be protocol error");

    // read_file forwards arguments and returns bounded single text JSON.
    let (is_err, v) = c.tool_call(
        "read_file",
        json!({"volume_id": 1, "path": "/hello.txt", "mode": "text", "length": 999999}),
    );
    assert!(!is_err, "read_file error: {v}");
    let eq = v["echo_query"].as_str().unwrap();
    assert!(eq.contains("volume_id=1"));
    assert!(eq.contains("mode=text"));
    assert!(eq.contains("length=999999"));
    assert!(eq.contains("path=%2Fhello.txt"));

    // Write tools route to existing endpoints with header auth.
    let (is_err, v) = c.tool_call("add_tag", json!({"node_id": 1, "label": "x"}));
    assert!(!is_err, "add_tag error: {v}");
    let last = mock_a.reqs().pop().unwrap();
    assert_eq!(last.method, "POST");
    assert_eq!(last.target, "/api/tags");
    assert!(last.auth_ok);
    let body: Value = serde_json::from_str(&last.body).unwrap();
    assert_eq!(body["node_id"], json!(1));
    assert_eq!(body["label"], json!("x"));
    let (is_err, _) = c.tool_call("add_note", json!({"node_id": 1, "body": "note"}));
    assert!(!is_err);
    let last = mock_a.reqs().pop().unwrap();
    assert_eq!(last.target, "/api/notes");
    assert!(last.body.contains("\"body\":\"note\""));

    // Resources: summary omits top lists; notes envelope; triage/latest before triage -> NO_TRIAGE.
    let rr = c.request("resources/read", json!({"uri": "forlite://case/summary"}));
    let text = rr["result"]["contents"][0]["text"].as_str().unwrap();
    let summary: Value = serde_json::from_str(text).unwrap();
    assert_eq!(summary["case_id"], json!("case-a"));
    assert!(summary.get("totals").is_some());
    assert!(summary.get("sources").is_some());
    assert!(summary.get("locked_volumes").is_some());
    assert!(summary.get("top_largest").is_none());
    assert_eq!(rr["result"]["contents"][0]["mimeType"], json!("application/json"));
    let rr = c.request("resources/read", json!({"uri": "forlite://case/notes"}));
    let notes: Value =
        serde_json::from_str(rr["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(notes["returned"], json!(1));
    let rr = c.request("resources/read", json!({"uri": "forlite://case/triage/latest"}));
    assert!(rr.get("error").is_some(), "expected NO_TRIAGE error: {rr}");
    assert_eq!(rr["error"]["data"]["error"]["code"], json!("NO_TRIAGE"));
    let rr = c.request("resources/read", json!({"uri": "forlite://case/unknown"}));
    assert!(rr.get("error").is_some());
    assert_eq!(rr["error"]["code"], json!(-32002));

    // Audit JSONL in the case folder, no session token.
    let audit_a = dir_a.join("mcp_audit.jsonl");
    let audit_text = fs::read_to_string(&audit_a).expect("audit log missing");
    assert!(!audit_text.contains(token_a), "audit log leaked token");
    let entries: Vec<Value> = audit_text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(entries.iter().any(|e| e["tool"] == json!("case_state") && e["status"] == json!("ok")));
    assert!(entries.iter().any(|e| e["tool"] == json!("add_tag") && e["status"] == json!("ok")));
    assert!(entries.iter().any(|e| e["tool"] == json!("case_state") && e["status"] == json!("error") && e["error_code"] == json!("INVALID_ARGUMENT")));
    for e in &entries {
        assert!(e.get("ts").is_some());
        assert!(e.get("result_bytes").is_some());
        assert!(e.get("duration_ms").is_some());
        assert!(e.get("args").is_some());
    }

    // Switch active state to mock B; the next call must bind to case-b.
    let reqs_a_before_switch = mock_a.reqs().len();
    write_state(&state_file, mock_b.addr.port(), token_b, std::process::id(), "case-b", &case_b);
    let (is_err, v) = c.tool_call("case_state", json!({}));
    assert!(!is_err, "case_state B error: {v}");
    assert_eq!(v["case_id"], json!("case-b"));
    assert_eq!(mock_a.reqs().len(), reqs_a_before_switch, "old server must not be called after switch");
    let reqs_b = mock_b.reqs();
    assert!(reqs_b.iter().any(|r| r.target == "/api/mcp/state" && r.auth_ok));
    let audit_b = dir_b.join("mcp_audit.jsonl");
    let audit_b_text = fs::read_to_string(&audit_b).expect("audit log B missing");
    assert!(audit_b_text.contains("case_state"));
    assert!(!audit_b_text.contains(token_b));

    // Case closed (state file removed): next call fails NO_ACTIVE_CASE and does not fall back.
    let reqs_b_before_close = mock_b.reqs().len();
    fs::remove_file(&state_file).unwrap();
    let (is_err, v) = c.tool_call("case_state", json!({}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("NO_ACTIVE_CASE"));
    let rr = c.request("resources/read", json!({"uri": "forlite://case/summary"}));
    assert!(rr.get("error").is_some());
    assert_eq!(rr["error"]["data"]["error"]["code"], json!("NO_ACTIVE_CASE"));
    assert_eq!(mock_b.reqs().len(), reqs_b_before_close);
    assert_eq!(mock_a.reqs().len(), reqs_a_before_switch);

    // Stale state: dead pid -> STALE_STATE, file not deleted, no fallback.
    write_state(&state_file, mock_b.addr.port(), token_b, 999_999, "case-b", &case_b);
    let (is_err, v) = c.tool_call("case_state", json!({}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("STALE_STATE"));
    assert!(state_file.is_file(), "formcp must not delete stale state");
    assert_eq!(mock_b.reqs().len(), reqs_b_before_close);
    // Invalid JSON state -> STALE_STATE.
    fs::write(&state_file, b"{not json").unwrap();
    let (is_err, v) = c.tool_call("case_state", json!({}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("STALE_STATE"));
    // Missing case file referenced by state -> STALE_STATE.
    write_state(&state_file, mock_b.addr.port(), token_b, std::process::id(), "case-b", &dir.join("missing.db"));
    let (is_err, v) = c.tool_call("case_state", json!({}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("STALE_STATE"));
    // Wrong token in state -> HTTP 401 mapped to UNAUTHENTICATED (single error result).
    write_state(&state_file, mock_b.addr.port(), "wrong-token", std::process::id(), "case-b", &case_b);
    let (is_err, v) = c.tool_call("case_state", json!({}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("UNAUTHENTICATED"));
}

#[test]
fn mcp_stdio_missing_state_and_print_config() {
    let dir = tmpdir("missing");
    let state_file = dir.join("state").join("active.json");
    let mut c = McpClient::spawn(
        &["--state-file", state_file.to_str().unwrap()],
        &[],
    );
    c.init();
    // Tool list works without an active case.
    let tools_res = c.request("tools/list", json!({}));
    assert_eq!(tools_res["result"]["tools"].as_array().unwrap().len(), 13);
    let (is_err, v) = c.tool_call("case_state", json!({}));
    assert!(is_err);
    assert_eq!(v["error"]["code"], json!("NO_ACTIVE_CASE"));
    let rr = c.request("resources/read", json!({"uri": "forlite://case/summary"}));
    assert!(rr.get("error").is_some());
    assert_eq!(rr["error"]["data"]["error"]["code"], json!("NO_ACTIVE_CASE"));
    assert!(!state_file.exists(), "formcp must not create state file");

    // print-config prints command + env + JSON/TOML/YAML snippets.
    let out = Command::new(env!("CARGO_BIN_EXE_forlite-mcp"))
        .args([
            "print-config",
            "--state-file",
            state_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "print-config failed: {:?}", out);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("forlite-mcp"));
    assert!(text.contains("FORLITE_STATE_FILE="));
    assert!(text.contains(state_file.to_str().unwrap()));
    assert!(text.contains("\"mcpServers\""));
    assert!(text.contains("[mcp_servers.forlite]"));
    assert!(text.contains("mcp_servers:"));

    // Install/disconnect CLI on explicit harness inside a temp HOME.
    let home = dir.join("home");
    fs::create_dir_all(home.join(".cursor")).unwrap();
    fs::write(home.join(".cursor/mcp.json"), r#"{"mcpServers":{"keep":{"command":"keep"}}}"#).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_forlite-mcp"))
        .args([
            "install",
            "--harness",
            "cursor",
            "--state-file",
            state_file.to_str().unwrap(),
        ])
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(out.status.success());
    let out_json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out_json[0]["changed"], json!(true));
    let cfg: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".cursor/mcp.json")).unwrap()).unwrap();
    assert_eq!(cfg["mcpServers"]["keep"]["command"], json!("keep"));
    assert_eq!(
        cfg["mcpServers"]["forlite"]["command"],
        json!(env!("CARGO_BIN_EXE_forlite-mcp"))
    );
    let out = Command::new(env!("CARGO_BIN_EXE_forlite-mcp"))
        .args(["disconnect", "--harness", "cursor"])
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(out.status.success());
    let cfg: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".cursor/mcp.json")).unwrap()).unwrap();
    assert_eq!(cfg["mcpServers"]["keep"]["command"], json!("keep"));
    assert!(cfg["mcpServers"].get("forlite").is_none());
}

#[test]
fn audit_sanitizes_secrets_and_truncates_args() {
    use formcp::audit::{audit_entry, sanitize_args};
    let mut args = serde_json::Map::new();
    args.insert("token".into(), json!("super-secret-token"));
    args.insert("passphrase".into(), json!("my-luka-passphrase"));
    args.insert("q".into(), json!("x".repeat(5000)));
    for i in 0..100 {
        args.insert(format!("k{i}"), json!("v".repeat(120)));
    }
    let clean = sanitize_args(&args);
    let s = clean.to_string();
    assert!(!s.contains("super-secret-token"));
    assert!(!s.contains("my-luka-passphrase"));
    assert_eq!(clean["token"], json!("[redacted]"));
    assert_eq!(clean["passphrase"], json!("[redacted]"));
    assert!(s.len() <= 1200, "args not bounded: {}", s.len());
    assert!(clean.get("_omitted").is_some(), "large args should be bounded");
    // Single long argument: truncated per-value.
    let mut one = serde_json::Map::new();
    one.insert("q".into(), json!("x".repeat(5000)));
    one.insert("token".into(), json!("super-secret-token"));
    let c1 = sanitize_args(&one);
    let q = c1["q"].as_str().unwrap();
    assert!(q.len() <= 170, "q too long: {}", q.len());
    assert!(q.ends_with('…'));
    assert_eq!(c1["token"], json!("[redacted]"));
    assert!(!c1.to_string().contains("super-secret-token"));
    let entry = audit_entry("add_note", &args, 123, 45, "ok", None);
    let line = entry.to_string();
    assert!(!line.contains("super-secret-token"));
    assert!(!line.contains("my-luka-passphrase"));
    assert_eq!(entry["tool"], json!("add_note"));
    assert_eq!(entry["result_bytes"], json!(123));
    assert_eq!(entry["duration_ms"], json!(45));
    assert_eq!(entry["status"], json!("ok"));
}

#[test]
fn harness_install_merge_backup_idempotent_and_disconnect() {
    use formcp::install::{
        detect, disconnect_detected, disconnect_harness, harness_ids, install_detected,
        install_harness, print_config_text, print_configs,
    };

    let dir = tmpdir("install");
    let home = dir.join("home");
    let originals: BTreeMap<&str, (&str, &str)> = BTreeMap::from([
        (
            "claude-code",
            (".claude.json", r#"{"theme":"dark","mcpServers":{"other":{"command":"other"}}}"#),
        ),
        (
            "claude-desktop",
            (
                ".config/Claude/claude_desktop_config.json",
                r#"{"mcpServers":{"keep":{"command":"keep","args":["a"]}}}"#,
            ),
        ),
        ("cursor", (".cursor/mcp.json", r#"{"mcpServers":{}}"#)),
        (
            "codex",
            (
                ".codex/config.toml",
                "model = \"o3\"\n\n[mcp_servers.other]\ncommand = \"other\"\nargs = [\"a\"]\n",
            ),
        ),
        (
            "opencode",
            (
                ".config/opencode/opencode.json",
                r#"{"theme":"x","mcp":{"other":{"type":"local","command":["other"]}}}"#,
            ),
        ),
        (
            "hermes-agent",
            (
                ".hermes/config.yaml",
                "model: x\nmcp_servers:\n  other:\n    command: \"other\"\n\nlogging:\n  level: info\n",
            ),
        ),
        ("pi", (".pi/agent/mcp.json", r#"{"mcpServers":{}}"#)),
    ]);
    for (_, (rel, content)) in &originals {
        let p = home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, content).unwrap();
    }

    assert_eq!(harness_ids().len(), 7);
    let info = detect(&home);
    assert_eq!(info.len(), 7);
    for h in &info {
        assert!(h.installed, "{} should be detected", h.id);
        assert!(!h.connected, "{} should start disconnected", h.id);
    }

    let state_file = dir.join("state").join("active.json");
    let state_str = state_file.to_string_lossy().to_string();
    let outcomes = install_detected(&home, &state_str);
    assert_eq!(outcomes.len(), 7);
    for o in &outcomes {
        assert!(o.changed, "{} not changed: {:?}", o.harness, o.error);
        assert!(o.error.is_none());
        let bak = o.backup.as_ref().expect("backup path missing");
        assert!(Path::new(bak).is_file(), "backup file missing: {bak}");
    }
    let first_install: BTreeMap<String, String> = originals
        .keys()
        .map(|id| {
            let rel = originals[id].0;
            let text = fs::read_to_string(home.join(rel)).unwrap();
            (id.to_string(), text)
        })
        .collect();

    // Backups contain the original files.
    for (id, (rel, original)) in &originals {
        let p = home.join(rel);
        let bak = p.with_file_name(format!(
            "{}.bak",
            p.file_name().unwrap().to_str().unwrap()
        ));
        assert_eq!(fs::read_to_string(&bak).unwrap(), *original, "backup mismatch for {id}");
    }

    // JSON configs preserve unrelated keys and add only the forlite entry.
    let claude: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert_eq!(claude["theme"], json!("dark"));
    assert_eq!(claude["mcpServers"]["other"]["command"], json!("other"));
    let entry = &claude["mcpServers"]["forlite"];
    assert_eq!(entry["command"], json!("forlite-mcp"));
    assert_eq!(entry["args"], json!([]));
    assert_eq!(entry["env"]["FORLITE_STATE_FILE"], json!(state_str));
    assert!(entry.get("type").is_none());
    let desktop: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".config/Claude/claude_desktop_config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(desktop["mcpServers"]["keep"]["command"], json!("keep"));
    assert_eq!(desktop["mcpServers"]["forlite"]["command"], json!("forlite-mcp"));
    let opencode: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".config/opencode/opencode.json")).unwrap())
            .unwrap();
    assert_eq!(opencode["theme"], json!("x"));
    assert_eq!(opencode["mcp"]["other"]["command"], json!(["other"]));
    assert_eq!(opencode["mcp"]["forlite"]["type"], json!("local"));
    assert_eq!(opencode["mcp"]["forlite"]["command"], json!(["forlite-mcp"]));
    assert_eq!(opencode["mcp"]["forlite"]["enabled"], json!(true));
    assert_eq!(opencode["mcp"]["forlite"]["environment"]["FORLITE_STATE_FILE"], json!(state_str));
    let pi: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".pi/agent/mcp.json")).unwrap()).unwrap();
    assert_eq!(pi["mcpServers"]["forlite"]["command"], json!("forlite-mcp"));

    // TOML: preserves existing sections and appends the forlite table.
    let codex = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(codex.contains("model = \"o3\""));
    assert!(codex.contains("[mcp_servers.other]"));
    assert!(codex.contains("command = \"other\""));
    assert!(codex.contains("[mcp_servers.forlite]"));
    assert!(codex.contains("command = \"forlite-mcp\""));
    assert!(codex.contains(&format!("FORLITE_STATE_FILE = \"{}\"", state_str)));

    // YAML: preserves other keys and adds forlite under mcp_servers.
    let hermes = fs::read_to_string(home.join(".hermes/config.yaml")).unwrap();
    assert!(hermes.contains("model: x"));
    assert!(hermes.contains("  other:\n    command: \"other\""));
    assert!(hermes.contains("logging:\n  level: info"));
    assert!(hermes.contains("  forlite:\n    command: \"forlite-mcp\"\n    args: []"));
    assert!(hermes.contains(&format!(
        "    env:\n      FORLITE_STATE_FILE: \"{}\"",
        state_str
    )));
    assert!(hermes.contains("    enabled: true"));

    // detect reports connected for all seven.
    let after = detect(&home);
    assert!(after.iter().all(|h| h.connected), "not all connected: {after:?}");

    // Second install is a no-op (idempotent): unchanged, no backup, bytes identical.
    let second = install_detected(&home, &state_str);
    assert_eq!(second.len(), 7);
    for o in &second {
        assert!(!o.changed, "{} changed on second install: {:?}", o.harness, o.error);
        assert!(o.backup.is_none());
        let rel = originals[o.harness.as_str()].0;
        let text = fs::read_to_string(home.join(rel)).unwrap();
        assert_eq!(text, first_install[&o.harness], "{} changed on reinstall", o.harness);
    }

    // Disconnect removes only the forlite entry/blocks and is idempotent.
    let disc = disconnect_detected(&home);
    assert_eq!(disc.len(), 7);
    for o in &disc {
        assert!(o.changed, "{} not disconnected: {:?}", o.harness, o.error);
        assert!(o.error.is_none());
    }
    let claude: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert_eq!(claude["theme"], json!("dark"));
    assert_eq!(claude["mcpServers"]["other"]["command"], json!("other"));
    assert!(claude["mcpServers"].get("forlite").is_none());
    let opencode: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".config/opencode/opencode.json")).unwrap())
            .unwrap();
    assert!(opencode["mcp"].get("forlite").is_none());
    assert_eq!(opencode["mcp"]["other"]["command"], json!(["other"]));
    let codex = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(!codex.contains("[mcp_servers.forlite]"));
    assert!(codex.contains("[mcp_servers.other]"));
    assert!(codex.contains("model = \"o3\""));
    let hermes = fs::read_to_string(home.join(".hermes/config.yaml")).unwrap();
    assert!(!hermes.contains("forlite"));
    assert!(hermes.contains("  other:\n    command: \"other\""));
    assert!(hermes.contains("logging:\n  level: info"));
    assert!(hermes.contains("model: x"));
    let pi: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".pi/agent/mcp.json")).unwrap()).unwrap();
    assert!(pi["mcpServers"].get("forlite").is_none());

    let disc2 = disconnect_detected(&home);
    assert!(disc2.is_empty(), "nothing should remain connected: {disc2:?}");

    // Hermes config without mcp_servers: install adds the header; disconnect removes it.
    let home2 = dir.join("home2");
    fs::create_dir_all(home2.join(".hermes")).unwrap();
    fs::write(home2.join(".hermes/config.yaml"), "model: y\n").unwrap();
    let o = install_harness(&home2, "hermes-agent", &state_str);
    assert!(o.changed && o.error.is_none(), "{o:?}");
    let y = fs::read_to_string(home2.join(".hermes/config.yaml")).unwrap();
    assert!(y.starts_with("model: y\n\nmcp_servers:\n  forlite:\n"));
    let o = disconnect_harness(&home2, "hermes-agent");
    assert!(o.changed && o.error.is_none(), "{o:?}");
    let y = fs::read_to_string(home2.join(".hermes/config.yaml")).unwrap();
    assert_eq!(y, "model: y\n");

    // Unknown harness and invalid JSON config report a clean error and do not clobber.
    let bad = install_harness(&home2, "nope", &state_str);
    assert!(!bad.changed);
    assert!(bad.error.as_deref().unwrap().contains("unknown harness"));
    let bad_disc = disconnect_harness(&home2, "nope");
    assert!(bad_disc.error.is_some());
    let home3 = dir.join("home3");
    fs::create_dir_all(home3.join(".cursor")).unwrap();
    fs::write(home3.join(".cursor/mcp.json"), "{broken").unwrap();
    let o = install_harness(&home3, "cursor", &state_str);
    assert!(!o.changed);
    assert!(o.error.unwrap().contains("invalid JSON"));
    assert_eq!(fs::read_to_string(home3.join(".cursor/mcp.json")).unwrap(), "{broken");

    // Manual snippets are complete and copy-ready.
    let snippets = print_configs(&state_str);
    assert_eq!(snippets.len(), 4);
    let all = print_config_text(&state_str);
    assert!(all.contains("Command: forlite-mcp"));
    assert!(all.contains(&format!("Env: FORLITE_STATE_FILE={state_str}")));
    for s in &snippets {
        assert!(!s.content.trim().is_empty());
        assert!(s.content.contains(&state_str), "snippet {} missing state file", s.label);
    }
    let json_snip: Value = serde_json::from_str(&snippets[0].content).unwrap();
    assert_eq!(json_snip["mcpServers"]["forlite"]["command"], json!("forlite-mcp"));
    let toml_snip = snippets.iter().find(|s| s.language == "toml").unwrap();
    assert!(toml_snip.content.contains("[mcp_servers.forlite]"));
    let yaml_snip = snippets.iter().find(|s| s.language == "yaml").unwrap();
    assert!(yaml_snip.content.contains("mcp_servers:\n  forlite:"));
}
