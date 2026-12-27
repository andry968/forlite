//! Local HTTP server for forlite: JSON API + embedded SPA.
//!
//! Security: binds to 127.0.0.1 only, and every /api/* call requires the
//! session token (`x-forlite-token` header or `?token=` query). M5 adds a
//! case store: the server can run with no active case and show the
//! Open/New case landing page.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::{Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use clap::Parser;
use forcore::archive;
use forcore::carve;
use forcore::cases;
use forcore::cluster;
use forcore::db::{Db, NodeRec};
use forcore::document;
use forcore::email;
use forcore::forensics;
use forcore::inspect;
use forcore::luks::CryptCtx;
use forcore::overview;
use forcore::web;
use forcore::scan::{scan, ScanOpts};
use forcore::{ops, report, triage};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}
mod mcp_api;

#[derive(Parser, Clone)]
#[command(name = "forlite-server", version)]
struct Args {
    /// Optional direct case file (.db). When omitted, the server starts at the
    /// Open/New case landing page and uses `--cases-dir` for saved cases.
    #[arg(long, env = "FORLITE_CASE")]
    case: Option<PathBuf>,
    /// Directory where saved cases live (one `<id>.db` per case).
    #[arg(long, env = "FORLITE_CASES_DIR")]
    cases_dir: Option<PathBuf>,
    /// Portable data directory: cases go to `<dir>/cases` and MCP state to
    /// `<dir>/forlite/active.json` unless the explicit flags/env are set.
    #[arg(long, env = "FORLITE_DATA_DIR")]
    data_dir: Option<PathBuf>,
    #[arg(long, default_value_t = 8765)]
    port: u16,
    /// Session token. Default: random from the OS RNG.
    #[arg(long)]
    token: Option<String>,
    /// Do not open the browser automatically.
    #[arg(long)]
    no_open: bool,
    /// Runtime state file read by `forlite-mcp` (default `~/.forlite/active.json`
    /// on Unix, `%LOCALAPPDATA%\forlite\active.json` on Windows).
    #[arg(long, env = "FORLITE_STATE_FILE")]
    state_file: Option<PathBuf>,
    /// Exit cleanly when stdin reaches EOF (used by the Tauri desktop sidecar).
    #[arg(long)]
    watch_stdin: bool,
    /// Exit cleanly when this parent PID is no longer alive (desktop sidecar watchdog).
    #[arg(long)]
    parent_pid: Option<u32>,
}

struct ActiveCase {
    id: Option<String>,
    title: String,
    path: PathBuf,
    db: Db,
    /// LUKS keys per volume, memory only (lost when the case closes or the
    /// server stops).
    keys: HashMap<i64, Arc<CryptCtx>>,
    /// Cached `/api/overview` payload (filter source + value); cleared on any
    /// case mutation.
    overview_cache: Option<(Option<i64>, Value)>,
    /// Last triage report run in this case (shown by Overview / Report).
    last_triage: Option<triage::TriageReport>,
    /// Last carve scan result in this case (M12 `list_artifacts(type=carved)`),
    /// memory only; cleared when case data changes.
    last_carved: Option<Value>,
}

#[derive(Clone)]
struct App {
    cases_dir: PathBuf,
    active: Arc<Mutex<Option<ActiveCase>>>,
    token: Arc<String>,
    events: broadcast::Sender<String>,
    /// Set to true on graceful shutdown so long-lived SSE streams end and do
    /// not hold the axum graceful shutdown open.
    shutdown: tokio::sync::watch::Sender<bool>,
    port: u16,
    state_file: PathBuf,
}

struct ApiErr(anyhow::Error);

impl From<anyhow::Error> for ApiErr {
    fn from(e: anyhow::Error) -> Self {
        ApiErr(e)
    }
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        let msg = format!("{:#}", self.0);
        (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
    }
}

fn random_token() -> anyhow::Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("cannot generate random token: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Run a closure against the active case on a blocking thread.
async fn run_case<T, F>(st: &App, f: F) -> Result<T, ApiErr>
where
    T: Send + 'static,
    F: FnOnce(&mut ActiveCase) -> anyhow::Result<T> + Send + 'static,
{
    let active = st.active.clone();
    tokio::task::spawn_blocking(move || {
        let mut guard = active.lock().unwrap();
        let case = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no case is open"))?;
        f(case)
    })
    .await
    .map_err(|e| ApiErr(e.into()))?
    .map_err(ApiErr)
}

fn default_state_file() -> PathBuf {
    forcore::paths::default_state_file()
}

fn open_browser_url(url: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

const REPO_URL: &str = "https://github.com/andry968/forlite";
const UPDATE_ENDPOINT: &str = "https://andry968.github.io/forlite/latest.json";
const OFFLINE_UPDATE_MSG: &str = "You need to be online to check for updates.";

fn update_endpoint() -> String {
    std::env::var("FORLITE_UPDATE_ENDPOINT")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| UPDATE_ENDPOINT.to_string())
}

/// Compare two dotted versions (`x.y.z`, optional `-prerelease`).
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    fn split(v: &str) -> (Vec<u64>, Option<&str>) {
        let v = v.trim().trim_start_matches('v');
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (v, None),
        };
        let nums = core
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>();
        (nums, pre)
    }
    let (an, ap) = split(a);
    let (bn, bp) = split(b);
    for i in 0..an.len().max(bn.len()).max(3) {
        let x = an.get(i).copied().unwrap_or(0);
        let y = bn.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    match (ap, bp) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(x), Some(y)) => x.cmp(y),
    }
}

async fn check_update_from(endpoint: &str, current: &str) -> Value {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .connect_timeout(Duration::from_secs(2))
        .user_agent(format!("Forlite/{current}"))
        .build()
    {
        Ok(c) => c,
        Err(_) => {
            return json!({
                "ok": false,
                "current_version": current,
                "update_available": false,
                "error": OFFLINE_UPDATE_MSG,
            });
        }
    };
    let body = match client.get(endpoint).send().await {
        Ok(res) if res.status().is_success() => match res.text().await {
            Ok(t) => t,
            Err(_) => {
                return json!({
                    "ok": false,
                    "current_version": current,
                    "update_available": false,
                    "error": OFFLINE_UPDATE_MSG,
                });
            }
        },
        _ => {
            return json!({
                "ok": false,
                "current_version": current,
                "update_available": false,
                "error": OFFLINE_UPDATE_MSG,
            });
        }
    };
    let manifest: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(_) => {
            return json!({
                "ok": false,
                "current_version": current,
                "update_available": false,
                "error": OFFLINE_UPDATE_MSG,
            });
        }
    };
    let Some(latest) = manifest.get("version").and_then(|v| v.as_str()) else {
        return json!({
            "ok": false,
            "current_version": current,
            "update_available": false,
            "error": OFFLINE_UPDATE_MSG,
        });
    };
    let notes = manifest.get("notes").and_then(|v| v.as_str());
    let pub_date = manifest.get("pub_date").and_then(|v| v.as_str());
    let url = manifest
        .get("platforms")
        .and_then(|p| p.get("linux-x86_64"))
        .and_then(|p| p.get("url"))
        .and_then(|v| v.as_str());
    let update_available = compare_versions(latest, current) == std::cmp::Ordering::Greater;
    json!({
        "ok": true,
        "current_version": current,
        "latest_version": latest,
        "update_available": update_available,
        "notes": notes,
        "pub_date": pub_date,
        "url": url,
        "release_url": format!("{REPO_URL}/releases/tag/v{}", latest.trim_start_matches('v')),
    })
}

fn build_router(state: App) -> Router {
    Router::new()
        .route("/api/cases", get(api_cases).post(api_create_case))
        .route("/api/cases/{id}/open", post(api_open_case))
        .route("/api/cases/{id}/close", post(api_close_case))
        .route("/api/cases/{id}", axum::routing::delete(api_delete_case))
        .route("/api/state", get(api_state))
        .route("/api/version", get(api_version))
        .route("/api/update-check", get(api_update_check))
        .route("/api/sources", post(api_add_source))
        .route("/api/sources/{id}", axum::routing::delete(api_delete_source))
        .route("/api/dir", get(api_dir))
        .route("/api/tree", get(api_tree))
        .route("/api/browse", get(api_browse))
        .route("/api/mkdir", post(api_mkdir))
        .route("/api/content", get(api_content))
        .route("/api/fileinfo", get(api_fileinfo))
        .route("/api/hash", get(api_hash))
        .route("/api/metadata", get(api_metadata))
        .route("/api/strings", get(api_strings))
        .route("/api/raw", get(api_raw))
        .route("/api/rawslice", get(api_rawslice))
        .route("/api/archive", get(api_archive))
        .route("/api/archive/entry", get(api_archive_entry))
        .route("/api/document", get(api_document))
        .route("/api/export", post(api_export))
        .route("/api/search", get(api_search))
        .route("/api/search-content", get(api_search_content))
        .route("/api/timeline", get(api_timeline))
        .route("/api/timeline/cluster", get(api_timeline_cluster))
        .route("/api/tags", get(api_tags).post(api_add_tag))
        .route("/api/tags/{id}", axum::routing::delete(api_del_tag))
        .route("/api/grep", post(api_grep))
        .route("/api/unlock", post(api_unlock))
        .route("/api/triage", post(api_triage))
        .route("/api/report", get(api_report))
        .route("/api/overview", get(api_overview))
        .route("/api/notes", get(api_notes).post(api_add_note))
        .route("/api/notes/{id}", axum::routing::delete(api_del_note))
        .route("/api/rules", get(api_rules).put(api_put_rules))
        .route("/api/case-note", get(api_case_note).put(api_put_case_note))
        .route("/api/artifacts/email", get(api_email_list))
        .route("/api/artifacts/email/messages", get(api_email_messages))
        .route("/api/artifacts/web", get(api_web_artifacts))
        .route("/api/artifacts/deleted", get(api_deleted_files))
        .route("/api/artifacts/carved", post(api_carved_scan))
        .route("/api/artifacts/carved/info", get(api_carved_info))
        .route("/api/artifacts/carved/raw", get(api_carved_raw))
        .route("/api/artifacts/carved/export", post(api_carved_export))
        .route("/api/events", get(api_events))
        // M12: MCP API (read-only + existing tags/notes) and UI setup helpers.
        .route("/api/mcp/state", get(mcp_api::api_mcp_state))
        .route("/api/mcp/overview", get(mcp_api::api_mcp_overview))
        .route("/api/mcp/tree", get(mcp_api::api_mcp_tree))
        .route("/api/mcp/search", get(mcp_api::api_mcp_search))
        .route("/api/mcp/file", get(mcp_api::api_mcp_file))
        .route("/api/mcp/timeline", get(mcp_api::api_mcp_timeline))
        .route("/api/mcp/triage", post(mcp_api::api_mcp_triage))
        .route("/api/mcp/triage/findings", get(mcp_api::api_mcp_triage_findings))
        .route("/api/mcp/triage/latest", get(mcp_api::api_mcp_triage_latest))
        .route("/api/mcp/grep", post(mcp_api::api_mcp_grep))
        .route("/api/mcp/artifacts", get(mcp_api::api_mcp_artifacts))
        .route("/api/mcp/annotations", get(mcp_api::api_mcp_annotations))
        .route("/api/mcp/status", get(mcp_api::api_mcp_ui_status))
        .route("/api/mcp/install", post(mcp_api::api_mcp_ui_install))
        .route("/api/mcp/disconnect", post(mcp_api::api_mcp_ui_disconnect))
        .layer(middleware::from_fn_with_state(state.clone(), auth_mw))
        .fallback(serve_asset)
        .with_state(state)
}

async fn shutdown_signal(
    watch_stdin: bool,
    parent_pid: Option<u32>,
    shutdown: tokio::sync::watch::Sender<bool>,
) {
    let (tx, mut rx) = tokio::sync::oneshot::channel::<()>();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let signal_watch = shutdown.clone();
    let trigger = {
        let tx = tx.clone();
        move || {
            // Notify SSE streams first so graceful shutdown can finish quickly.
            let _ = shutdown.send(true);
            if let Some(s) = tx.lock().unwrap().take() {
                let _ = s.send(());
            }
        }
    };
    if watch_stdin {
        let trigger = trigger.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            let mut stdin = std::io::stdin();
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        trigger();
                        break;
                    }
                    Ok(_) => {}
                }
            }
        });
    }
    if let Some(pid) = parent_pid {
        if pid != 0 && pid != std::process::id() {
            let trigger = trigger.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(1000));
                if !formcp::transport::pid_alive(pid) {
                    trigger();
                    break;
                }
            });
        }
    }
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = term => {}
        _ = &mut rx => {}
    }
    // Also notify SSE streams on ctrl-c/SIGTERM so graceful shutdown completes.
    let _ = signal_watch.send(true);
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let token = match args.token.clone() {
        Some(t) => t,
        None => random_token()?,
    };
    let (events, _) = broadcast::channel::<String>(64);
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let cases_dir = args
        .cases_dir
        .clone()
        .or_else(|| args.data_dir.as_ref().map(|d| d.join("cases")))
        .unwrap_or_else(cases::default_cases_dir);
    let _ = std::fs::create_dir_all(&cases_dir);
    let state_file = args
        .state_file
        .clone()
        .or_else(|| {
            args.data_dir
                .as_ref()
                .map(|d| d.join("forlite").join("active.json"))
        })
        .unwrap_or_else(default_state_file);

    let active = if let Some(path) = &args.case {
        let db = Db::open(path)?;
        let title = cases::title_for_path(path);
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| cases::valid_id(s))
            .map(|s| s.to_string());
        Some(ActiveCase {
            id,
            title,
            path: path.clone(),
            db,
            keys: HashMap::new(),
            overview_cache: None,
            last_triage: None,
            last_carved: None,
        })
    } else {
        None
    };

    let addr = SocketAddr::from(([127, 0, 0, 1], args.port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let port = listener.local_addr()?.port();

    if let Some(case) = &active {
        let cid = mcp_api::case_id_string(case.id.as_deref(), &case.path);
        if let Err(e) = mcp_api::write_active_state(&state_file, port, &token, &cid, &case.path) {
            eprintln!("warning: cannot write MCP state file: {e}");
        }
    }

    let state = App {
        cases_dir: cases_dir.clone(),
        active: Arc::new(Mutex::new(active)),
        token: Arc::new(token.clone()),
        events,
        shutdown: shutdown_tx.clone(),
        port,
        state_file: state_file.clone(),
    };
    let app = build_router(state.clone());

    let url = format!("http://127.0.0.1:{port}/?token={}", state.token);
    println!("forlite server");
    if let Some(p) = &args.case {
        println!("  case : {}", p.display());
    }
    println!("  cases: {}", cases_dir.display());
    println!("  mcp   : {}", state_file.display());
    println!("  open : {url}");

    if !args.no_open {
        open_browser_url(&url);
    }

    let serve = std::future::IntoFuture::into_future(
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal(
                args.watch_stdin,
                args.parent_pid,
                shutdown_tx,
            )),
    );
    tokio::pin!(serve);
    // Only bound the graceful drain AFTER shutdown is triggered; the server
    // itself must stay alive indefinitely while waiting for that trigger.
    let drain_deadline = async {
        while !*shutdown_rx.borrow() {
            if shutdown_rx.changed().await.is_err() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    };
    tokio::select! {
        res = &mut serve => match res {
            Ok(()) => {}
            Err(e) => eprintln!("server error: {e}"),
        },
        _ = drain_deadline => eprintln!("warning: graceful shutdown timed out"),
    }
    mcp_api::remove_active_state_if_owner(&state_file, std::process::id(), port, &token);
    Ok(())
}

async fn auth_mw(State(st): State<App>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if path.starts_with("/api/") {
        let hdr_ok = req
            .headers()
            .get("x-forlite-token")
            .and_then(|v| v.to_str().ok())
            .map(|v| v == st.token.as_str())
            .unwrap_or(false);
        if path.starts_with("/api/mcp/") {
            // MCP auth is header-only; never accept the token via query string.
            if !hdr_ok {
                return mcp_api::unauthorized_response();
            }
        } else {
            let want = format!("token={}", *st.token);
            let query_ok = req
                .uri()
                .query()
                .map(|q| q.split('&').any(|p| p == want))
                .unwrap_or(false);
            if !hdr_ok && !query_ok {
                return (StatusCode::UNAUTHORIZED, "invalid token").into_response();
            }
        }
    }
    next.run(req).await
}

async fn api_version() -> Json<Value> {
    Json(json!({
        "name": "Forlite",
        "version": env!("CARGO_PKG_VERSION"),
        "repo": REPO_URL,
    }))
}

async fn api_update_check() -> Json<Value> {
    let endpoint = update_endpoint();
    let current = env!("CARGO_PKG_VERSION");
    Json(check_update_from(&endpoint, current).await)
}

// ---------------- case store (M5) ----------------

fn case_info_json(c: &cases::CaseInfo) -> Value {
    json!({
        "id": c.id,
        "title": c.title,
        "created_at": c.created_at,
        "updated_at": c.updated_at,
        "source_count": c.source_count,
    })
}

async fn api_cases(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    let dir = st.cases_dir.clone();
    let active = st.active.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let list = cases::list_cases(&dir)?;
        let (active_id, active_title) = {
            let g = active.lock().unwrap();
            match g.as_ref() {
                Some(c) => (
                    c.id.clone().map(Value::String).unwrap_or(Value::Null),
                    Some(c.title.clone()),
                ),
                None => (Value::Null, None),
            }
        };
        Ok(json!({
            "cases": list.iter().map(case_info_json).collect::<Vec<_>>(),
            "active": active_id,
            "active_title": active_title,
            "version": env!("CARGO_PKG_VERSION"),
        }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct CreateCaseReq {
    title: String,
    /// Optional first evidence path: when present it is added and indexed.
    #[serde(default)]
    path: String,
    passphrase: Option<String>,
}

async fn api_create_case(
    State(st): State<App>,
    Json(req): Json<CreateCaseReq>,
) -> Result<Json<Value>, ApiErr> {
    if req.title.trim().is_empty() {
        return Err(ApiErr(anyhow::anyhow!("case name is empty")));
    }
    let dir = st.cases_dir.clone();
    let active = st.active.clone();
    let events = st.events.clone();
    let port = st.port;
    let state_file = st.state_file.clone();
    let token = (*st.token).clone();
    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let info = cases::create_case(&dir, &req.title)?;
        let db = Db::open(&info.path)?;
        let mut case = ActiveCase {
            id: Some(info.id.clone()),
            title: info.title.clone(),
            path: info.path.clone(),
            db,
            keys: HashMap::new(),
            overview_cache: None,
            last_triage: None,
            last_carved: None,
        };
        let mut source_summary: Option<Value> = None;
        let path = req.path.trim().to_string();
        if !path.is_empty() {
            let _ = events.send(
                json!({"type": "source", "state": "starting", "path": path}).to_string(),
            );
            let _ = events.send(
                json!({"type": "source", "state": "progress", "stage": "creating case", "done": 0, "total": 100}).to_string(),
            );
            let opts = ops::AddOpts {
                passphrase: req.passphrase.filter(|p| !p.is_empty()),
            };
            let mut prog = |stage: &str, done: u64, total: u64| {
                let _ = events.send(
                    json!({"type": "source", "state": "progress", "stage": stage, "done": done, "total": total})
                        .to_string(),
                );
            };
            match ops::add_source_opts_progress(&mut case.db, Path::new(&path), &case.path, &opts, &mut prog) {
                Ok(s) => {
                    for (vid, ctx) in &s.unlocked {
                        case.keys.insert(*vid, ctx.clone());
                    }
                    let _ = events.send(
                        json!({"type": "source", "state": "ready", "source_id": s.source_id})
                            .to_string(),
                    );
                    source_summary = Some(json!({
                        "source_id": s.source_id,
                        "entries": s.entries,
                        "logs": s.logs,
                        "unlocked": s.unlocked.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
                    }));
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    let _ = events.send(
                        json!({"type": "source", "state": "error", "path": path, "error": msg})
                            .to_string(),
                    );
                    drop(case);
                    let _ = cases::delete_case(&dir, &info.id);
                    return Err(e);
                }
            }
        }
        *active.lock().unwrap() = Some(case);
        if let Err(e) = mcp_api::write_active_state(&state_file, port, &token, &info.id, &info.path) {
            eprintln!("warning: cannot write MCP state file: {e}");
        }
        let info_now = cases::list_cases(&dir)
            .ok()
            .and_then(|l| l.into_iter().find(|c| c.id == info.id))
            .unwrap_or(info);
        Ok(json!({
            "case": case_info_json(&info_now),
            "source": source_summary,
        }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(res))
}

async fn api_open_case(
    State(st): State<App>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiErr> {
    let dir = st.cases_dir.clone();
    let active = st.active.clone();
    let port = st.port;
    let state_file = st.state_file.clone();
    let token = (*st.token).clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let path = cases::case_path(&dir, &id)?;
        if !path.is_file() {
            anyhow::bail!("case not found");
        }
        let db = Db::open(&path)?;
        let title = cases::title_for_path(&path);
        // Replacing the active case drops its DB and clears in-memory LUKS keys.
        *active.lock().unwrap() = Some(ActiveCase {
            id: Some(id.clone()),
            title: title.clone(),
            path: path.clone(),
            db,
            keys: HashMap::new(),
            overview_cache: None,
            last_triage: None,
            last_carved: None,
        });
        if let Err(e) = mcp_api::write_active_state(&state_file, port, &token, &id, &path) {
            eprintln!("warning: cannot write MCP state file: {e}");
        }
        let info = cases::list_cases(&dir)?
            .into_iter()
            .find(|c| c.id == id)
            .unwrap_or(cases::CaseInfo {
                id,
                title,
                created_at: 0,
                updated_at: 0,
                source_count: 0,
                path,
            });
        Ok(json!({ "case": case_info_json(&info) }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

async fn api_close_case(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    *st.active.lock().unwrap() = None;
    mcp_api::remove_active_state_if_owner(
        &st.state_file,
        std::process::id(),
        st.port,
        st.token.as_str(),
    );
    Ok(Json(json!({ "closed": true })))
}

async fn api_delete_case(
    State(st): State<App>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiErr> {
    let dir = st.cases_dir.clone();
    let active = st.active.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        {
            let g = active.lock().unwrap();
            if let Some(c) = g.as_ref() {
                if c.id.as_deref() == Some(id.as_str()) {
                    anyhow::bail!("close the case before deleting it");
                }
            }
        }
        cases::delete_case(&dir, &id)?;
        Ok(json!({ "deleted": id }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

// ---------------- existing workspace endpoints (active case) ----------------

fn node_json(n: &NodeRec) -> Value {
    json!({
        "id": n.id,
        "inode": n.inode,
        "name": n.name,
        "path": n.path,
        "kind": n.kind,
        "size": n.size,
        "mode": n.mode,
        "uid": n.uid,
        "gid": n.gid,
        "atime": n.atime,
        "mtime": n.mtime,
        "ctime": n.ctime,
        "crtime": n.crtime,
        "deleted": n.deleted,
    })
}

async fn api_state(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, |case| -> anyhow::Result<Value> {
        let d = &case.db;
        let key_ids: Vec<i64> = case.keys.keys().copied().collect();
        let mut sources = Vec::new();
        for s in d.sources()? {
            let mut vols = Vec::new();
            for vol in d.volumes(s.id)? {
                let stt = d.stats(vol.id)?;
                let luks = vol.luks_meta();
                let luks_locked = vol.fs_type == "luks";
                vols.push(json!({
                    "id": vol.id,
                    "idx": vol.idx,
                    "offset": vol.offset,
                    "length": vol.length,
                    "fs_type": vol.fs_type,
                    "label": vol.label,
                    "name": vol.name,
                    "luks": luks,
                    "luks_locked": luks_locked,
                    "key_in_memory": key_ids.contains(&vol.id),
                    "stats": {
                        "total": stt.total, "dirs": stt.dirs, "files": stt.files,
                        "deleted": stt.deleted, "bytes": stt.bytes
                    }
                }));
            }
            sources.push(json!({
                "id": s.id,
                "path": s.path,
                "format": s.format,
                "size": s.size,
                "state": s.state,
                "error": s.error,
                "volumes": vols,
            }));
        }
        Ok(json!({
            "case": case.title,
            "case_id": case.id,
            "case_title": case.title,
            "case_path": case.path.to_string_lossy(),
            "version": env!("CARGO_PKG_VERSION"),
            "sources": sources,
        }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct AddReq {
    path: String,
    passphrase: Option<String>,
}

async fn api_add_source(
    State(st): State<App>,
    Json(req): Json<AddReq>,
) -> Result<Json<Value>, ApiErr> {
    let _ = st.events.send(
        json!({"type": "source", "state": "starting", "path": req.path}).to_string(),
    );
    let events = st.events.clone();
    let progress_events = st.events.clone();
    let path_for_err = req.path.clone();
    let res = run_case(&st, move |case| -> anyhow::Result<Value> {
        let opts = ops::AddOpts {
            passphrase: req.passphrase.filter(|p| !p.is_empty()),
        };
        let case_path = case.path.clone();
        let mut prog = |stage: &str, done: u64, total: u64| {
            let _ = progress_events.send(
                json!({"type": "source", "state": "progress", "stage": stage, "done": done, "total": total})
                    .to_string(),
            );
        };
        let s = ops::add_source_opts_progress(
            &mut case.db,
            Path::new(&req.path),
            &case_path,
            &opts,
            &mut prog,
        )?;
        for (vid, ctx) in &s.unlocked {
            case.keys.insert(*vid, ctx.clone());
        }
        case.overview_cache = None;
        case.last_triage = None;
        case.last_carved = None;
        let _ = case.db.artifact_clear();
        Ok(json!({
            "source_id": s.source_id,
            "entries": s.entries,
            "logs": s.logs,
            "unlocked": s.unlocked.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        }))
    })
    .await;
    match res {
        Ok(summary) => {
            let _ = events.send(
                json!({"type": "source", "state": "ready", "source_id": summary["source_id"]})
                    .to_string(),
            );
            Ok(Json(summary))
        }
        Err(e) => {
            let _ = events.send(
                json!({"type": "source", "state": "error", "path": path_for_err, "error": format!("{:#}", e.0)})
                    .to_string(),
            );
            Err(e)
        }
    }
}

async fn api_delete_source(
    State(st): State<App>,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let events = st.events.clone();
    let res = run_case(&st, move |case| -> anyhow::Result<Value> {
        let case_path = case.path.clone();
        let removed = ops::remove_source(&case.db, &case_path, id)?;
        for vid in &removed.volumes {
            case.keys.remove(vid);
        }
        case.overview_cache = None;
        case.last_triage = None;
        case.last_carved = None;
        Ok(json!({
            "source_id": removed.source_id,
            "entries": removed.entries,
            "volumes": removed.volumes,
        }))
    })
    .await?;
    let _ = events.send(
        json!({"type": "source", "state": "removed", "source_id": id}).to_string(),
    );
    Ok(Json(res))
}

async fn api_events(
    State(st): State<App>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let rx = st.events.subscribe();
    let mut shutdown = st.shutdown.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(text) => Some(Ok(Event::default().event("change").data(text))),
        Err(_) => None,
    });
    let stream = futures_util::StreamExt::take_until(stream, async move {
        while !*shutdown.borrow() {
            if shutdown.changed().await.is_err() {
                break;
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn serve_asset(uri: Uri) -> Response {
    let raw = uri.path().trim_start_matches('/');
    let path = if raw.is_empty() { "index.html" } else { raw };
    if let Some(&(_, bytes, mime)) = assets::ASSETS.iter().find(|(n, _, _)| *n == path) {
        let cache = if path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return (
            [(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, cache)],
            bytes,
        )
            .into_response();
    }
    if !path.contains('.') {
        if let Some(&(_, bytes, mime)) = assets::ASSETS.iter().find(|(n, _, _)| *n == "index.html")
        {
            return (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                bytes,
            )
                .into_response();
        }
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}

#[derive(Deserialize)]
struct DirQuery {
    volume_id: i64,
    #[serde(default = "root_path")]
    path: String,
    limit: Option<usize>,
    deleted: Option<bool>,
}

fn root_path() -> String {
    "/".to_string()
}

async fn api_dir(State(st): State<App>, Query(q): Query<DirQuery>) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let nodes = case
            .db
            .list_dir(q.volume_id, &q.path, q.limit.unwrap_or(500), q.deleted)?;
        Ok(json!({ "path": q.path, "nodes": nodes.iter().map(node_json).collect::<Vec<_>>() }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct TreeQuery {
    volume_id: i64,
}

async fn api_tree(
    State(st): State<App>,
    Query(q): Query<TreeQuery>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let nodes = case.db.nodes_for_volume(q.volume_id)?;
        Ok(json!({
            "nodes": nodes.iter().map(node_json).collect::<Vec<_>>(),
        }))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- browse / mkdir ----------------

#[derive(Deserialize)]
struct BrowseQuery {
    path: Option<String>,
}

fn browse_home() -> PathBuf {
    forcore::paths::home_dir()
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| {
            #[cfg(windows)]
            {
                let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
                PathBuf::from(format!("{drive}\\"))
            }
            #[cfg(not(windows))]
            {
                PathBuf::from("/")
            }
        })
}

fn metadata_hidden(name: &str, meta: &std::fs::Metadata) -> bool {
    if name.starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return (meta.file_attributes() & 0x2) != 0;
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn canonical_clean(p: &Path) -> PathBuf {
    forcore::paths::clean_canonical(std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
}

fn is_image_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    const EXTS: &[&str] = &[
        ".img", ".dd", ".raw", ".bin", ".vmdk", ".vdi", ".e01", ".ex01", ".l01", ".qcow2",
        ".vhdx", ".vhd", ".iso", ".dmg", ".lvm", ".001", ".aff", ".ad1",
    ];
    EXTS.iter().any(|e| l.ends_with(e))
}

fn dir_writable(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o222) != 0
    }
    #[cfg(not(unix))]
    {
        !meta.permissions().readonly()
    }
}

async fn api_browse(Query(q): Query<BrowseQuery>) -> Result<Json<Value>, ApiErr> {
    let raw = q.path.unwrap_or_default().trim().to_string();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let home = browse_home();
        let mut p = if raw.is_empty() {
            home.clone()
        } else if raw == "~" {
            home.clone()
        } else if let Some(rest) = raw.strip_prefix("~/") {
            home.join(rest)
        } else {
            PathBuf::from(&raw)
        };
        if p.is_relative() {
            p = std::env::current_dir()?.join(p);
        }
        let meta = std::fs::metadata(&p)
            .map_err(|e| anyhow::anyhow!("cannot access `{}`: {e}", p.display()))?;
        if meta.is_file() {
            p = p
                .parent()
                .map(PathBuf::from)
                .ok_or_else(|| anyhow::anyhow!("file path has no parent directory"))?;
        } else if !meta.is_dir() {
            anyhow::bail!("`{}` is not a directory or regular file", p.display());
        }
        let dir = canonical_clean(&p);

        let mut rows: Vec<(bool, bool, bool, String, PathBuf, u64, bool, bool)> = Vec::new();
        let rd = std::fs::read_dir(&dir)
            .map_err(|e| anyhow::anyhow!("cannot read `{}`: {e}", dir.display()))?;
        let mut truncated = false;
        for e in rd {
            let Ok(e) = e else { continue };
            let name = e.file_name().to_string_lossy().to_string();
            let path = e.path();
            let meta = match std::fs::metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let is_dir = meta.is_dir();
            let symlink = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
            let image = !is_dir && is_image_name(&name);
            let hidden = metadata_hidden(&name, &meta);
            let writable = is_dir && dir_writable(&path);
            if rows.len() >= 5000 {
                truncated = true;
                break;
            }
            rows.push((
                is_dir,
                image,
                hidden,
                name,
                path,
                if is_dir { 0 } else { meta.len() },
                symlink,
                writable,
            ));
        }
        rows.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.to_lowercase().cmp(&b.3.to_lowercase()))
        });

        let mut shortcuts: Vec<Value> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut push_sc = |name: &str, path: PathBuf| {
            if !path.is_dir() {
                return;
            }
            let ps = path.to_string_lossy().to_string();
            if seen.contains(&ps) {
                return;
            }
            seen.push(ps.clone());
            shortcuts.push(json!({ "name": name, "path": ps }));
        };
        push_sc("Home", home);
        #[cfg(unix)]
        {
            push_sc("Root /", PathBuf::from("/"));
            push_sc("/tmp", PathBuf::from("/tmp"));
            push_sc("/mnt", PathBuf::from("/mnt"));
            push_sc("/media", PathBuf::from("/media"));
            push_sc("/run/media", PathBuf::from("/run/media"));
        }
        #[cfg(windows)]
        {
            for c in 'A'..='Z' {
                let drive = PathBuf::from(format!("{c}:\\"));
                if drive.is_dir() {
                    push_sc(&format!("Drive {c}:"), drive);
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            push_sc("Working folder", cwd);
        }

        let entries: Vec<Value> = rows
            .iter()
            .map(|(is_dir, image, hidden, name, path, size, symlink, writable)| {
                json!({
                    "name": name,
                    "path": path.to_string_lossy(),
                    "is_dir": is_dir,
                    "is_image": image,
                    "hidden": hidden,
                    "size": size,
                    "symlink": symlink,
                    "writable": writable,
                })
            })
            .collect();
        let parent = if forcore::paths::is_root(&dir) {
            None
        } else {
            dir.parent().map(|p| p.to_string_lossy().to_string())
        };
        Ok(json!({
            "path": dir.to_string_lossy(),
            "parent": parent,
            "shortcuts": shortcuts,
            "entries": entries,
            "truncated": truncated,
            "writable": dir_writable(&dir),
        }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct MkdirReq {
    path: String,
    name: String,
}

async fn api_mkdir(Json(req): Json<MkdirReq>) -> Result<Json<Value>, ApiErr> {
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        let name = req.name.trim();
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || name.contains('\0')
        {
            anyhow::bail!("invalid folder name");
        }
        let parent = PathBuf::from(&req.path);
        if !parent.is_dir() {
            anyhow::bail!("`{}` is not a directory", parent.display());
        }
        let target = parent.join(name);
        if target.exists() {
            anyhow::bail!("a folder or file named `{name}` already exists");
        }
        std::fs::create_dir(&target)
            .map_err(|e| anyhow::anyhow!("cannot create folder: {e}"))?;
        let canon = canonical_clean(&target);
        Ok(json!({ "path": canon.to_string_lossy() }))
    })
    .await
    .map_err(|e| ApiErr(e.into()))??;
    Ok(Json(v))
}

// ---------------- content / file info (M6) / viewers (M7) ----------------

#[derive(Deserialize)]
struct ContentQuery {
    volume_id: i64,
    path: String,
    limit: Option<usize>,
    #[serde(default)]
    download: Option<bool>,
}

fn looks_text(b: &[u8]) -> bool {
    if b.is_empty() {
        return true;
    }
    let head = &b[..b.len().min(64 * 1024)];
    if head.contains(&0) {
        return false;
    }
    let printable = head
        .iter()
        .filter(|&&c| c == b'\n' || c == b'\r' || c == b'\t' || (0x20..0x7f).contains(&c))
        .count();
    printable * 100 / head.len() >= 85
}

fn load_node(case: &ActiveCase, volume_id: i64, path: &str) -> anyhow::Result<(NodeRec, forcore::db::SourceRec, forcore::db::VolumeRec)> {
    let d = &case.db;
    let node = d
        .find_path(volume_id, path)?
        .ok_or_else(|| anyhow::anyhow!("path not found"))?;
    let vol = d
        .volume_by_id(volume_id)?
        .ok_or_else(|| anyhow::anyhow!("volume not found"))?;
    let src = d
        .source_by_id(vol.source_id)?
        .ok_or_else(|| anyhow::anyhow!("source not found"))?;
    Ok((node, src, vol))
}

/// Clone the node/source/volume metadata and in-memory key under the case
/// lock, so the heavy source-file I/O can run without blocking other API calls.
struct NodeIo {
    node: NodeRec,
    src: forcore::db::SourceRec,
    vol: forcore::db::VolumeRec,
    key: Option<Arc<CryptCtx>>,
}

fn prepare_node(case: &ActiveCase, volume_id: i64, path: &str) -> anyhow::Result<NodeIo> {
    let (node, src, vol) = load_node(case, volume_id, path)?;
    let key = case.keys.get(&volume_id).cloned();
    Ok(NodeIo {
        node,
        src,
        vol,
        key,
    })
}

async fn blocking_io<T, F>(f: F) -> Result<T, ApiErr>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiErr(e.into()))?
        .map_err(ApiErr)
}

async fn api_content(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let limit = q.limit.unwrap_or(256 * 1024).min(1024 * 1024);
    let (node, src_rec, vol_rec, key, tags) = run_case(&st, move |case| -> anyhow::Result<_> {
        let (node, src_rec, vol_rec) = load_node(case, q.volume_id, &q.path)?;
        let tags: Vec<Value> = case
            .db
            .tags_for_node(node.id)?
            .iter()
            .map(tag_json)
            .collect();
        let key = case.keys.get(&q.volume_id).cloned();
        Ok((node, src_rec, vol_rec, key, tags))
    })
    .await?;
    let node_for_io = node.clone();
    let bytes = blocking_io(move || {
        if node_for_io.kind == forcore::db::KIND_DIR {
            Ok(Vec::new())
        } else {
            ops::read_node_head_key(&src_rec, &vol_rec, &node_for_io, limit, key.as_ref())
        }
    })
    .await?;
    let total = node.size.max(0) as usize;
    let truncated = total > bytes.len();
    let textual = node.kind == forcore::db::KIND_DIR || looks_text(&bytes);
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(Json(json!({
        "node": node_json(&node),
        "tags": tags,
        "preview": if textual { "text" } else { "hex" },
        "bytes_returned": bytes.len(),
        "truncated": truncated,
        "data_base64": data,
    })))
}

async fn api_fileinfo(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let (io, notes, hash, source_id) = run_case(&st, move |case| -> anyhow::Result<_> {
        let io = prepare_node(case, q.volume_id, &q.path)?;
        let source_id = io.src.id;
        let notes: Vec<Value> = case
            .db
            .notes_for_node(io.node.id)?
            .into_iter()
            .map(|n| {
                json!({
                    "id": n.id,
                    "node_id": n.node_id,
                    "body": n.body,
                    "created_at": n.created_at,
                    "updated_at": n.updated_at,
                })
            })
            .collect();
        let cached = case.db.get_hash_cache(io.node.id)?;
        let hash = cached
            .filter(|h| h.size == io.node.size && !h.sha1.is_empty())
            .map(|h| {
                json!({
                    "sha256": h.sha256,
                    "sha1": h.sha1,
                    "md5": h.md5,
                    "size": h.size,
                    "computed_at": h.computed_at,
                })
            });
        Ok((io, notes, hash, source_id))
    })
    .await?;
    let is_dir = io.node.kind == forcore::db::KIND_DIR;
    let node_name = io.node.name.clone();
    let node = io.node.clone();
    let vol_id = io.vol.id;
    let (mismatch, encrypted, file_type, mime, category, viewer) = if is_dir {
        (
            None,
            None,
            "Directory".to_string(),
            "inode/directory".to_string(),
            "directory".to_string(),
            None,
        )
    } else {
        let (head, name) = blocking_io(move || {
            let head = ops::read_node_head_key(&io.src, &io.vol, &io.node, 64 * 1024, io.key.as_ref())
                .unwrap_or_default();
            Ok((head, node_name))
        })
        .await?;
        let ti = inspect::detect_type(&name, &head);
        let mismatch = forensics::mismatch(&name, &ti);
        let encrypted = forensics::detect_encryption(&name, &head);
        (mismatch, encrypted, ti.file_type, ti.mime, ti.category, ti.viewer)
    };
    Ok(Json(json!({
        "node": node_json(&node),
        "volume_id": vol_id,
        "source_id": source_id,
        "file_type": file_type,
        "mime": mime,
        "category": category,
        "viewer": viewer,
        "mismatch": mismatch,
        "encrypted": encrypted,
        "notes": notes,
        "hash": hash,
    })))
}

async fn api_hash(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let prep = run_case(&st, move |case| -> anyhow::Result<(Option<Value>, Option<NodeIo>)> {
        let io = prepare_node(case, q.volume_id, &q.path)?;
        if io.node.kind == forcore::db::KIND_DIR {
            anyhow::bail!("cannot hash a directory");
        }
        if let Some(h) = case.db.get_hash_cache(io.node.id)? {
            if h.size == io.node.size && !h.sha1.is_empty() {
                return Ok((Some(json!({
                    "sha256": h.sha256,
                    "sha1": h.sha1,
                    "md5": h.md5,
                    "size": h.size,
                    "computed_at": h.computed_at,
                    "cached": true,
                })), None));
            }
        }
        Ok((None, Some(io)))
    })
    .await?;
    let (cached, io) = prep;
    if let Some(v) = cached {
        return Ok(Json(v));
    }
    let io = io.expect("node io");
    let node = io.node.clone();
    let (sha256, sha1, md5) = blocking_io(move || {
        let img = forcore::image::Image::open(&io.src.path)
            .map_err(|e| anyhow::anyhow!("cannot open source: {e:#}"))?;
        let view = ops::open_view_with_key(&img, &io.vol, io.key.as_ref())?;
        inspect::hash_view(&view, io.node.size.max(0) as u64)
    })
    .await?;
    let computed_at = forcore::db::now_secs();
    let (node_id, size, sha256_c, sha1_c, md5_c) = (
        node.id,
        node.size,
        sha256.clone(),
        sha1.clone(),
        md5.clone(),
    );
    let _ = run_case(&st, move |case| -> anyhow::Result<Value> {
        case.db
            .put_hash_cache(node_id, size, &sha256_c, &sha1_c, &md5_c)?;
        Ok(Value::Null)
    })
    .await?;
    Ok(Json(json!({
        "sha256": sha256,
        "sha1": sha1,
        "md5": md5,
        "size": node.size,
        "computed_at": computed_at,
        "cached": false,
    })))
}

async fn api_metadata(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let io = run_case(&st, move |case| {
        prepare_node(case, q.volume_id, &q.path)
    })
    .await?;
    let v = blocking_io(move || {
        if io.node.kind == forcore::db::KIND_DIR {
            anyhow::bail!("path is a directory");
        }
        let bytes = ops::read_node_head_key(
            &io.src,
            &io.vol,
            &io.node,
            16 * 1024 * 1024,
            io.key.as_ref(),
        )?;
        let rep = inspect::parse_metadata(&io.node.name, &bytes);
        let mut j = serde_json::to_value(&rep)?;
        j["file_type"] = json!(inspect::detect_type(&io.node.name, &bytes).file_type);
        Ok(j)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct StringsQuery {
    volume_id: i64,
    path: String,
    min: Option<usize>,
    limit: Option<usize>,
    max_bytes: Option<usize>,
}

async fn api_strings(
    State(st): State<App>,
    Query(q): Query<StringsQuery>,
) -> Result<Json<Value>, ApiErr> {
    let io = run_case(&st, move |case| {
        prepare_node(case, q.volume_id, &q.path)
    })
    .await?;
    let v = blocking_io(move || {
        if io.node.kind == forcore::db::KIND_DIR {
            anyhow::bail!("path is a directory");
        }
        let max_bytes = q.max_bytes.unwrap_or(8 * 1024 * 1024).min(32 * 1024 * 1024);
        let want = (io.node.size.max(0) as usize).min(max_bytes);
        let bytes = ops::read_node_head_key(&io.src, &io.vol, &io.node, want, io.key.as_ref())?;
        let res = inspect::extract_strings(
            &bytes,
            q.min.unwrap_or(4),
            q.limit.unwrap_or(2000).min(10000),
            max_bytes,
        );
        let mut j = serde_json::to_value(&res)?;
        j["file_size"] = json!(io.node.size);
        j["bytes_read"] = json!(bytes.len());
        Ok(j)
    })
    .await?;
    Ok(Json(v))
}

fn content_disposition(name: &str, download: bool) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let kind = if download { "attachment" } else { "inline" };
    format!("{kind}; filename=\"{}\"", clean.replace('"', "_"))
}

async fn api_raw(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiErr> {
    let want_download = q.download.unwrap_or(false);
    let io = run_case(&st, move |case| -> anyhow::Result<NodeIo> {
        let io = prepare_node(case, q.volume_id, &q.path)?;
        if io.node.kind == forcore::db::KIND_DIR {
            anyhow::bail!("path is a directory");
        }
        let cap = 64 * 1024 * 1024;
        if io.node.size > cap as i64 {
            anyhow::bail!("file is too large to stream in the preview ({})", io.node.size);
        }
        Ok(io)
    })
    .await?;
    let v = blocking_io(move || {
        let cap = 64 * 1024 * 1024;
        let bytes = ops::read_node_head_key(&io.src, &io.vol, &io.node, cap, io.key.as_ref())?;
        let ti = inspect::detect_type(&io.node.name, &bytes[..bytes.len().min(64 * 1024)]);
        Ok((bytes, ti.mime.clone(), io.node.name.clone()))
    })
    .await?;
    let (bytes, mime, name) = v;
    let total = bytes.len();
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|r| {
        let r = r.strip_prefix("bytes=")?;
        let r = r.split(',').next()?;
        let (a, b) = r.split_once('-')?;
        let start = if a.is_empty() { 0usize } else { a.parse::<usize>().ok()? };
        let end = if b.is_empty() {
            total.saturating_sub(1)
        } else {
            b.parse::<usize>().ok()?.min(total.saturating_sub(1))
        };
        if start > end || start >= total {
            None
        } else {
            Some((start, end))
        }
    });
    let mut resp_headers = vec![
        (header::CONTENT_TYPE, mime),
        (header::ACCEPT_RANGES, "bytes".to_string()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (
            header::CONTENT_DISPOSITION,
            content_disposition(&name, want_download),
        ),
    ];
    let (status, body) = if let Some((start, end)) = range {
        let slice = bytes[start..=end].to_vec();
        resp_headers.push((
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        ));
        resp_headers.push((header::CONTENT_LENGTH, slice.len().to_string()));
        (StatusCode::PARTIAL_CONTENT, slice)
    } else {
        resp_headers.push((header::CONTENT_LENGTH, bytes.len().to_string()));
        (StatusCode::OK, bytes)
    };
    let mut b = Response::builder().status(status);
    for (k, v) in resp_headers {
        b = b.header(k, v);
    }
    match b.body(axum::body::Body::from(body)) {
        Ok(r) => Ok(r),
        Err(_) => Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response()),
    }
}

#[derive(Deserialize)]
struct RawSliceQuery {
    source_id: i64,
    offset: u64,
    len: Option<usize>,
}

async fn api_rawslice(
    State(st): State<App>,
    Query(q): Query<RawSliceQuery>,
) -> Result<Json<Value>, ApiErr> {
    let path = run_case(&st, move |case| -> anyhow::Result<String> {
        let src = case
            .db
            .source_by_id(q.source_id)?
            .ok_or_else(|| anyhow::anyhow!("source not found"))?;
        Ok(src.work().to_string())
    })
    .await?;
    let v = blocking_io(move || {
        let len = q.len.unwrap_or(256).min(4096);
        let mut f = std::fs::File::open(&path)
            .map_err(|e| anyhow::anyhow!("cannot open source `{path}`: {e}"))?;
        let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
        f.seek(SeekFrom::Start(q.offset))
            .map_err(|e| anyhow::anyhow!("cannot seek: {e}"))?;
        let mut buf = vec![0u8; len];
        let mut got = 0usize;
        while got < len {
            let n = f.read(&mut buf[got..]).unwrap_or(0);
            if n == 0 {
                break;
            }
            got += n;
        }
        buf.truncate(got);
        Ok(json!({
            "source_id": q.source_id,
            "source_path": path,
            "file_size": file_len,
            "offset": q.offset,
            "data_base64": base64::engine::general_purpose::STANDARD.encode(&buf),
        }))
    })
    .await?;
    Ok(Json(v))
}

async fn api_archive(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let io = run_case(&st, move |case| -> anyhow::Result<NodeIo> {
        let io = prepare_node(case, q.volume_id, &q.path)?;
        if io.node.size > archive::MAX_ARCHIVE_BYTES as i64 {
            anyhow::bail!(
                "archive is too large to view ({} bytes, limit {})",
                io.node.size,
                archive::MAX_ARCHIVE_BYTES
            );
        }
        Ok(io)
    })
    .await?;
    let v = blocking_io(move || {
        let data = ops::read_node_head_key(
            &io.src,
            &io.vol,
            &io.node,
            archive::MAX_ARCHIVE_BYTES,
            io.key.as_ref(),
        )?;
        let a = archive::open_archive(&io.node.name, &data)?;
        Ok(json!({
            "format": a.format,
            "entries": a.entries,
            "entry_count": a.entries.len(),
            "limits": {
                "max_entries": archive::MAX_ENTRIES,
                "max_extract_bytes": archive::MAX_EXTRACT,
            }
        }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct ArchiveEntryQuery {
    volume_id: i64,
    path: String,
    index: Option<usize>,
    name: Option<String>,
}

async fn api_archive_entry(
    State(st): State<App>,
    Query(q): Query<ArchiveEntryQuery>,
) -> Result<Json<Value>, ApiErr> {
    let io = run_case(&st, move |case| -> anyhow::Result<NodeIo> {
        let io = prepare_node(case, q.volume_id, &q.path)?;
        if io.node.size > archive::MAX_ARCHIVE_BYTES as i64 {
            anyhow::bail!("archive is too large to view");
        }
        Ok(io)
    })
    .await?;
    let v = blocking_io(move || {
        let data = ops::read_node_head_key(
            &io.src,
            &io.vol,
            &io.node,
            archive::MAX_ARCHIVE_BYTES,
            io.key.as_ref(),
        )?;
        let a = archive::open_archive(&io.node.name, &data)?;
        let idx = match (q.index, &q.name) {
            (Some(i), _) => i,
            (None, Some(n)) => a
                .entries
                .iter()
                .position(|e| &e.name == n)
                .ok_or_else(|| anyhow::anyhow!("archive entry not found"))?,
            _ => anyhow::bail!("archive entry is not specified"),
        };
        let entry = a
            .entries
            .get(idx)
            .ok_or_else(|| anyhow::anyhow!("archive entry not found"))?
            .clone();
        let full = a.extract(idx, archive::MAX_EXTRACT)?;
        let preview_cap = 512 * 1024;
        let truncated = full.len() > preview_cap;
        let preview = &full[..full.len().min(preview_cap)];
        let ti = inspect::detect_type(&entry.name, &preview[..preview.len().min(64 * 1024)]);
        let mode = if looks_text(preview) {
            "text"
        } else if ti.category == "image" {
            "image"
        } else {
            "binary"
        };
        Ok(json!({
            "name": entry.name,
            "size": entry.size,
            "truncated": truncated,
            "mode": mode,
            "mime": ti.mime,
            "file_type": ti.file_type,
            "text": if mode == "text" { Some(String::from_utf8_lossy(preview).to_string()) } else { None },
            "data_base64": base64::engine::general_purpose::STANDARD.encode(preview),
        }))
    })
    .await?;
    Ok(Json(v))
}

async fn api_document(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let io = run_case(&st, move |case| {
        prepare_node(case, q.volume_id, &q.path)
    })
    .await?;
    let v = blocking_io(move || {
        if io.node.kind == forcore::db::KIND_DIR {
            anyhow::bail!("path is a directory");
        }
        let bytes = ops::read_node_head_key(
            &io.src,
            &io.vol,
            &io.node,
            64 * 1024 * 1024,
            io.key.as_ref(),
        )?;
        let doc = document::parse_document(&io.node.name, &bytes);
        Ok(serde_json::to_value(&doc)?)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct ExportReq {
    volume_id: i64,
    path: String,
    dest_dir: String,
    #[serde(default)]
    overwrite: bool,
}

async fn api_export(
    State(st): State<App>,
    Json(req): Json<ExportReq>,
) -> Result<Json<Value>, ApiErr> {
    let events = st.events.clone();
    let events_done = st.events.clone();
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let (node, src, vol) = load_node(case, req.volume_id, &req.path)?;
        let key = case.keys.get(&vol.id).cloned();
        let mut prog = |done: u64, total: u64, current: &str| {
            let _ = events.send(
                json!({
                    "type": "export",
                    "state": "progress",
                    "done": done,
                    "total": total,
                    "current": current,
                })
                .to_string(),
            );
        };
        let summary = ops::export_node(
            &case.db,
            &src,
            &vol,
            &node,
            Path::new(&req.dest_dir),
            req.overwrite,
            key.as_ref(),
            &mut prog,
        )?;
        Ok(json!({
            "files": summary.files,
            "bytes": summary.bytes,
            "target": summary.target,
        }))
    })
    .await;
    match &v {
        Ok(j) => {
            let _ = events_done.send(
                json!({"type": "export", "state": "done", "files": j["files"], "bytes": j["bytes"], "target": j["target"]})
                    .to_string(),
            );
        }
        Err(e) => {
            let _ = events_done.send(
                json!({"type": "export", "state": "error", "error": e.0.to_string()}).to_string(),
            );
        }
    }
    Ok(Json(v?))
}

// ---------------- search / timeline / tags / grep / unlock / triage / report ----------------

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    volume_id: Option<i64>,
    all: Option<bool>,
    limit: Option<usize>,
}

async fn api_search(
    State(st): State<App>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let d = &case.db;
        let mut out = Vec::new();
        let limit = q.limit.unwrap_or(200);
        for s in d.sources()? {
            for vol in d.volumes(s.id)? {
                if let Some(vid) = q.volume_id {
                    if vol.id != vid {
                        continue;
                    }
                } else if q.all != Some(true) {
                    continue;
                }
                for n in d.search_paths(vol.id, &q.q, limit)? {
                    let mut j = node_json(&n);
                    j["volume_id"] = json!(vol.id);
                    j["source_id"] = json!(s.id);
                    out.push(j);
                }
            }
        }
        Ok(json!({ "results": out }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct SearchContentQuery {
    q: String,
    source_id: Option<i64>,
    volume_id: Option<i64>,
    limit: Option<usize>,
}

async fn api_search_content(
    State(st): State<App>,
    Query(q): Query<SearchContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let d = &case.db;
        let limit = q.limit.unwrap_or(100).min(1000);
        let fq = forcore::db::fts_query(&q.q);
        if fq.trim().is_empty() {
            return Ok(json!({ "results": [] }));
        }
        let mut out = Vec::new();
        for s in d.sources()? {
            if let Some(sid) = q.source_id {
                if s.id != sid {
                    continue;
                }
            }
            for vol in d.volumes(s.id)? {
                if let Some(vid) = q.volume_id {
                    if vol.id != vid {
                        continue;
                    }
                }
                if out.len() >= limit {
                    break;
                }
                let remaining = limit - out.len();
                let hits = match d.search_content(Some(vol.id), &fq, remaining) {
                    Ok(h) => h,
                    Err(_) => continue,
                };
                for h in hits {
                    let mut j = node_json(&h.node);
                    j["volume_id"] = json!(vol.id);
                    j["source_id"] = json!(s.id);
                    j["snippet"] = json!(h.snippet);
                    out.push(j);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        Ok(json!({ "results": out }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct TimelineQuery {
    from: Option<i64>,
    to: Option<i64>,
    source_id: Option<i64>,
    volume_id: Option<i64>,
    dirs: Option<bool>,
    deleted: Option<bool>,
    limit: Option<usize>,
}

async fn api_timeline(
    State(st): State<App>,
    Query(q): Query<TimelineQuery>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let d = &case.db;
        let limit = q.limit.unwrap_or(300).min(5000);
        let from = q.from.unwrap_or(0);
        let to = q.to.unwrap_or(i64::MAX / 2);
        let mut rows: Vec<forcore::db::TimelineRow> = Vec::new();
        for s in d.sources()? {
            if let Some(sid) = q.source_id {
                if s.id != sid {
                    continue;
                }
            }
            for vol in d.volumes(s.id)? {
                if let Some(vid) = q.volume_id {
                    if vol.id != vid {
                        continue;
                    }
                }
                if let Ok(mut r) = d.timeline(
                    Some(vol.id),
                    from,
                    to,
                    q.dirs.unwrap_or(false),
                    q.deleted.unwrap_or(false),
                    limit,
                ) {
                    rows.append(&mut r);
                }
            }
        }
        rows.sort_by(|a, b| b.mtime.cmp(&a.mtime).then(b.id.cmp(&a.id)));
        rows.truncate(limit);
        let items: Vec<Value> = rows
            .iter()
            .map(|r| {
                json!({
                    "node_id": r.id,
                    "volume_id": r.volume_id,
                    "source_id": r.source_id,
                    "inode": r.inode,
                    "name": r.name,
                    "path": r.path,
                    "kind": r.kind,
                    "size": r.size,
                    "mode": r.mode,
                    "uid": r.uid,
                    "gid": r.gid,
                    "atime": r.atime,
                    "mtime": r.mtime,
                    "ctime": r.ctime,
                    "crtime": r.crtime,
                    "deleted": r.deleted,
                })
            })
            .collect();
        Ok(json!({ "events": items }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct ClusterQuery {
    source_id: Option<i64>,
    from: Option<i64>,
    to: Option<i64>,
    bucket: Option<i64>,
}

async fn api_timeline_cluster(
    State(st): State<App>,
    Query(q): Query<ClusterQuery>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let rep = cluster::build(&case.db, q.source_id, q.from, q.to, q.bucket)?;
        Ok(serde_json::to_value(rep)?)
    })
    .await?;
    Ok(Json(v))
}

fn tag_json(t: &forcore::db::TagView) -> Value {
    json!({
        "id": t.id,
        "node_id": t.node_id,
        "label": t.label,
        "created_at": t.created_at,
        "path": t.path,
        "name": t.name,
        "volume_id": t.volume_id,
        "source_id": t.source_id,
        "deleted": t.deleted,
    })
}

#[derive(Deserialize)]
struct TagsQuery {
    node_id: Option<i64>,
    label: Option<String>,
}

async fn api_tags(
    State(st): State<App>,
    Query(q): Query<TagsQuery>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let d = &case.db;
        let tags = match (q.node_id, &q.label) {
            (Some(nid), _) => d.tags_for_node(nid)?,
            (None, Some(l)) => d.nodes_by_tag(l, 1000)?,
            (None, None) => d.all_tags()?,
        };
        Ok(json!({ "tags": tags.iter().map(tag_json).collect::<Vec<_>>() }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct AddTagReq {
    node_id: i64,
    label: String,
}

async fn api_add_tag(
    State(st): State<App>,
    Json(req): Json<AddTagReq>,
) -> Result<Json<Value>, ApiErr> {
    if req.label.trim().is_empty() {
        return Err(ApiErr(anyhow::anyhow!("label is empty")));
    }
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        if case.db.node_by_id(req.node_id)?.is_none() {
            anyhow::bail!("node not found");
        }
        let id = case.db.add_tag(req.node_id, &req.label)?;
        case.overview_cache = None;
        Ok(json!({ "id": id, "node_id": req.node_id, "label": req.label.trim() }))
    })
    .await?;
    Ok(Json(v))
}

async fn api_del_tag(
    State(st): State<App>,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let n = case.db.remove_tag_by_id(id)?;
        case.overview_cache = None;
        Ok(json!({ "removed": n }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct GrepReq {
    #[serde(default)]
    patterns: Vec<String>,
    pattern: Option<String>,
    volume_id: Option<i64>,
    all: Option<bool>,
    max: Option<usize>,
}

async fn api_grep(State(st): State<App>, Json(req): Json<GrepReq>) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let d = &case.db;
        let mut targets = Vec::new();
        for s in d.sources()? {
            if let Some(vid) = req.volume_id {
                if d.volumes(s.id)?.iter().any(|v| v.id == vid) {
                    targets.push((s.id, s.work().to_string()));
                }
            } else if req.all == Some(true) {
                targets.push((s.id, s.work().to_string()));
            }
        }
        let mut pats = req.patterns.clone();
        if let Some(p) = &req.pattern {
            if !p.trim().is_empty() {
                pats.push(p.clone());
            }
        }
        if pats.is_empty() {
            anyhow::bail!("pattern is empty");
        }
        let pats: Vec<Vec<u8>> = pats.iter().map(|p| p.as_bytes().to_vec()).collect();
        let opts = ScanOpts {
            max_hits: req.max.unwrap_or(200),
            ..Default::default()
        };
        let mut out = Vec::new();
        for (sid, w) in targets {
            let r = scan(Path::new(&w), &pats, &opts)?;
            out.push(json!({
                "source_id": sid,
                "work_path": w,
                "bytes": r.bytes,
                "elapsed_ms": r.elapsed_ms,
                "mb_per_s": r.mb_per_s(),
                "truncated": r.truncated,
                "hits": r.hits.iter().map(|h| json!({
                    "offset": h.offset,
                    "pattern": h.pattern,
                    "pattern_text": pats[h.pattern].iter().map(|&b| b as char).collect::<String>(),
                    "context": h.context,
                })).collect::<Vec<_>>(),
            }));
        }
        Ok(json!({ "sources": out }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct UnlockReq {
    volume_id: i64,
    passphrase: String,
}

async fn api_unlock(
    State(st): State<App>,
    Json(req): Json<UnlockReq>,
) -> Result<Json<Value>, ApiErr> {
    if req.passphrase.is_empty() {
        return Err(ApiErr(anyhow::anyhow!("passphrase is empty")));
    }
    let events = st.events.clone();
    let vid = req.volume_id;
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let u = ops::unlock_volume(&mut case.db, req.volume_id, &req.passphrase)?;
        case.keys.insert(u.volume_id, u.ctx.clone());
        case.overview_cache = None;
        case.last_triage = None;
        case.last_carved = None;
        let _ = case.db.artifact_clear();
        Ok(json!({
            "volume_id": u.volume_id,
            "fs_type": u.fs_type,
            "label": u.label,
            "entries": u.entries,
            "logs": u.logs,
        }))
    })
    .await?;
    let _ = events.send(json!({"type": "unlock", "volume_id": vid, "state": "ready"}).to_string());
    Ok(Json(v))
}

#[derive(Deserialize)]
struct TriageReq {
    source_id: Option<i64>,
    #[serde(default)]
    quick: bool,
}

/// Interesting-file rules aktif: bawaan + custom (tersimpan di meta case) +
/// file opsional dari env `FORLITE_RULES`.
fn effective_rules(db: &Db) -> Vec<forensics::InterestingRule> {
    let mut rules = forensics::builtin_rules();
    if let Ok(Some(raw)) = db.get_meta("interesting_rules") {
        if let Ok(mut more) = serde_json::from_str::<Vec<forensics::InterestingRule>>(&raw) {
            rules.append(&mut more);
        }
    }
    if let Ok(p) = std::env::var("FORLITE_RULES") {
        if let Ok(raw) = std::fs::read_to_string(p) {
            if let Ok(mut more) = serde_json::from_str::<Vec<forensics::InterestingRule>>(&raw) {
                rules.append(&mut more);
            }
        }
    }
    rules
}

async fn api_triage(
    State(st): State<App>,
    Json(req): Json<TriageReq>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let opts = triage::TriageOpts {
            source_id: req.source_id,
            quick: req.quick,
            passphrase: None,
            keys: case.keys.clone(),
            rules: Some(effective_rules(&case.db)),
        };
        let rep = triage::run(&case.db, &opts)?;
        case.last_triage = Some(rep.clone());
        case.overview_cache = None;
        Ok(serde_json::to_value(&rep)?)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct ReportQuery {
    format: Option<String>,
    quick: Option<bool>,
    source_id: Option<i64>,
}

async fn api_report(
    State(st): State<App>,
    Query(q): Query<ReportQuery>,
) -> Result<Response, ApiErr> {
    let format = q.format.unwrap_or_else(|| "md".into()).to_ascii_lowercase();
        let body = run_case(&st, move |case| -> anyhow::Result<(String, String)> {
        let tr = triage::run(
            &case.db,
            &triage::TriageOpts {
                source_id: q.source_id,
                quick: q.quick.unwrap_or(false),
                passphrase: None,
                keys: case.keys.clone(),
                rules: Some(effective_rules(&case.db)),
            },
        )?;
        let rep = report::build(&case.db, tr, &case.path)?;
        match format.as_str() {
            "md" | "markdown" => Ok((
                report::render_markdown(&rep),
                "text/markdown; charset=utf-8".into(),
            )),
            "html" | "htm" => Ok((report::render_html(&rep), "text/html; charset=utf-8".into())),
            "json" => Ok((
                report::render_json(&rep)?,
                "application/json; charset=utf-8".into(),
            )),
            other => anyhow::bail!("unknown format `{other}` (use md|html|json)"),
        }
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, body.1),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body.0,
    )
        .into_response())
}

// ---------------- M8 Overview ----------------

#[derive(Deserialize)]
struct OverviewQuery {
    source_id: Option<i64>,
}

async fn api_overview(
    State(st): State<App>,
    Query(q): Query<OverviewQuery>,
) -> Result<Json<Value>, ApiErr> {
    let source_id = q.source_id;
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        if let Some((cached_key, cached)) = &case.overview_cache {
            if *cached_key == source_id {
                return Ok(cached.clone());
            }
        }
        let ov = overview::build_for_source(&case.db, case.last_triage.as_ref(), source_id)?;
        let v = serde_json::to_value(&ov)?;
        case.overview_cache = Some((source_id, v.clone()));
        Ok(v)
    })
    .await?;
    Ok(Json(v))
}

// ---------------- M9 Analyst notes ----------------

#[derive(Deserialize)]
struct NotesQuery {
    node_id: Option<i64>,
    q: Option<String>,
}

fn note_json(n: &forcore::db::NoteView) -> Value {
    json!({
        "id": n.id,
        "node_id": n.node_id,
        "body": n.body,
        "created_at": n.created_at,
        "updated_at": n.updated_at,
        "path": n.path,
        "name": n.name,
        "volume_id": n.volume_id,
        "source_id": n.source_id,
        "deleted": n.deleted,
    })
}

async fn api_notes(
    State(st): State<App>,
    Query(q): Query<NotesQuery>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let qstr = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let all = match qstr {
            Some(needle) => case.db.search_notes(needle, 500)?,
            None => case.db.all_notes()?,
        };
        let notes: Vec<Value> = all
            .iter()
            .filter(|n| q.node_id.map(|id| n.node_id == id).unwrap_or(true))
            .map(note_json)
            .collect();
        Ok(json!({ "notes": notes }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct RulesPutReq {
    rules: Vec<forensics::InterestingRule>,
}

async fn api_rules(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let custom: Vec<forensics::InterestingRule> = case
            .db
            .get_meta("interesting_rules")?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Ok(json!({
            "builtin": forensics::builtin_rules(),
            "custom": custom,
            "env_file": std::env::var("FORLITE_RULES").ok(),
        }))
    })
    .await?;
    Ok(Json(v))
}

async fn api_put_rules(
    State(st): State<App>,
    Json(req): Json<RulesPutReq>,
) -> Result<Json<Value>, ApiErr> {
    if req.rules.len() > 200 {
        return Err(ApiErr(anyhow::anyhow!("too many rules (max 200)")));
    }
    let mut cleaned: Vec<forensics::InterestingRule> = Vec::new();
    for r in req.rules {
        let clean_list = |xs: Vec<String>| -> Vec<String> {
            let mut out = Vec::new();
            for x in xs {
                let t = x.trim().to_string();
                if !t.is_empty() {
                    out.push(t);
                }
            }
            out
        };
        let rule = forensics::InterestingRule {
            id: r.id.trim().to_ascii_lowercase().replace(' ', "-"),
            reason: r.reason.trim().to_string(),
            extensions: clean_list(r.extensions)
                .into_iter()
                .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                .collect(),
            names: clean_list(r.names).into_iter().map(|n| n.to_ascii_lowercase()).collect(),
            paths: clean_list(r.paths).into_iter().map(|p| p.to_ascii_lowercase()).collect(),
        };
        if rule.extensions.is_empty() && rule.names.is_empty() && rule.paths.is_empty() {
            continue;
        }
        if rule.id.is_empty() {
            return Err(ApiErr(anyhow::anyhow!("rule id is empty")));
        }
        if rule.reason.is_empty() {
            return Err(ApiErr(anyhow::anyhow!("rule `{}` has an empty reason", rule.id)));
        }
        cleaned.push(rule);
    }
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let raw = serde_json::to_string(&cleaned)?;
        case.db.set_meta("interesting_rules", &raw)?;
        case.last_triage = None;
        case.overview_cache = None;
        Ok(json!({ "rules": cleaned }))
    })
    .await?;
    Ok(Json(v))
}

async fn api_case_note(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let body = case.db.get_meta("case_note")?.unwrap_or_default();
        Ok(json!({ "body": body }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct CaseNoteReq {
    body: String,
}

async fn api_put_case_note(
    State(st): State<App>,
    Json(req): Json<CaseNoteReq>,
) -> Result<Json<Value>, ApiErr> {
    if req.body.len() > 100_000 {
        return Err(ApiErr(anyhow::anyhow!("case note is too long (max 100000 chars)")));
    }
    let body = req.body.trim_end().to_string();
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        case.db.set_meta("case_note", &body)?;
        case.overview_cache = None;
        Ok(json!({ "body": body }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct AddNoteReq {
    id: Option<i64>,
    node_id: Option<i64>,
    body: String,
}

async fn api_add_note(
    State(st): State<App>,
    Json(req): Json<AddNoteReq>,
) -> Result<Json<Value>, ApiErr> {
    if req.body.trim().is_empty() {
        return Err(ApiErr(anyhow::anyhow!("note body is empty")));
    }
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let id = if let Some(id) = req.id {
            if !case.db.update_note(id, req.body.trim())? {
                anyhow::bail!("note not found");
            }
            id
        } else {
            let node_id = req
                .node_id
                .ok_or_else(|| anyhow::anyhow!("node_id is required"))?;
            if case.db.node_by_id(node_id)?.is_none() {
                anyhow::bail!("node not found");
            }
            case.db.add_note(node_id, req.body.trim())?
        };
        case.overview_cache = None;
        let n = case.db.all_notes()?.into_iter().find(|n| n.id == id);
        match n {
            Some(n) => Ok(note_json(&n)),
            None => Ok(json!({ "id": id })),
        }
    })
    .await?;
    Ok(Json(v))
}

async fn api_del_note(
    State(st): State<App>,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let n = case.db.delete_note(id)?;
        case.overview_cache = None;
        Ok(json!({ "removed": n }))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- M9 Artifacts: email + web ----------------

async fn api_email_list(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let sig = case.db.artifact_sig()?;
        if let Some(data) = case.db.artifact_get("email", &sig)? {
            if let Ok(v) = serde_json::from_str::<Value>(&data) {
                return Ok(v);
            }
        }
        let scan = email::scan_case(&case.db, &case.keys)?;
        let val = serde_json::to_value(&scan)?;
        case.db.artifact_put("email", &sig, &serde_json::to_string(&val)?)?;
        Ok(val)
    })
    .await?;
    Ok(Json(v))
}

async fn api_email_messages(
    State(st): State<App>,
    Query(q): Query<ContentQuery>,
) -> Result<Json<Value>, ApiErr> {
    let io = run_case(&st, move |case| {
        prepare_node(case, q.volume_id, &q.path)
    })
    .await?;
    let v = blocking_io(move || {
        if io.node.kind == forcore::db::KIND_DIR {
            anyhow::bail!("path is a directory");
        }
        if !email::is_email_candidate(&io.node.name) {
            anyhow::bail!("file is not an EML/MBOX message container");
        }
        let bytes = ops::read_node_head_key(
            &io.src,
            &io.vol,
            &io.node,
            email::MAX_MESSAGE_BYTES,
            io.key.as_ref(),
        )?;
        let msgs = email::parse_email_file(&io.node.name, &bytes);
        Ok(json!({ "messages": msgs }))
    })
    .await?;
    Ok(Json(v))
}

async fn api_web_artifacts(State(st): State<App>) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let sig = case.db.artifact_sig()?;
        if let Some(data) = case.db.artifact_get("web", &sig)? {
            if let Ok(v) = serde_json::from_str::<Value>(&data) {
                return Ok(v);
            }
        }
        let scan = web::scan_case(&case.db, &case.keys)?;
        let val = serde_json::to_value(&scan)?;
        case.db.artifact_put("web", &sig, &serde_json::to_string(&val)?)?;
        Ok(val)
    })
    .await?;
    Ok(Json(v))
}

// ---------------- M10 Deleted artifacts ----------------

#[derive(Deserialize)]
struct DeletedQuery {
    source_id: Option<i64>,
    q: Option<String>,
    limit: Option<usize>,
}

async fn api_deleted_files(
    State(st): State<App>,
    Query(q): Query<DeletedQuery>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let (total, rows) = case
            .db
            .deleted_files(q.source_id, q.q.as_deref(), q.limit.unwrap_or(1000))?;
        let files: Vec<Value> = rows
            .iter()
            .map(|r| {
                json!({
                    "node_id": r.node.id,
                    "inode": r.node.inode,
                    "name": r.node.name,
                    "path": r.node.path,
                    "kind": r.node.kind,
                    "size": r.node.size,
                    "mode": r.node.mode,
                    "uid": r.node.uid,
                    "gid": r.node.gid,
                    "atime": r.node.atime,
                    "mtime": r.node.mtime,
                    "ctime": r.node.ctime,
                    "crtime": r.node.crtime,
                    "deleted": r.node.deleted,
                    "volume_id": r.volume_id,
                    "source_id": r.source_id,
                    "fs_type": r.fs_type,
                    "volume_label": r.volume_label,
                })
            })
            .collect();
        Ok(json!({ "total": total, "files": files }))
    })
    .await?;
    Ok(Json(v))
}

// ---------------- M11 Native carving ----------------

fn carved_mime(kind: &str, head: &[u8]) -> (String, String, String) {
    let name = format!("carved.{}", kind.trim_start_matches('.'));
    let ti = inspect::detect_type(&name, head);
    (ti.mime, ti.file_type, ti.category)
}

fn load_volume(
    case: &ActiveCase,
    volume_id: i64,
) -> anyhow::Result<(forcore::db::VolumeRec, forcore::db::SourceRec)> {
    let vol = case
        .db
        .volume_by_id(volume_id)?
        .ok_or_else(|| anyhow::anyhow!("volume not found"))?;
    let src = case
        .db
        .source_by_id(vol.source_id)?
        .ok_or_else(|| anyhow::anyhow!("source not found"))?;
    Ok((vol, src))
}

fn read_view_prefix(view: &forcore::view::View, offset: u64, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    let mut got = 0usize;
    while got < len {
        match view.read_at(offset + got as u64, &mut buf[got..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    buf.truncate(got);
    buf
}

#[derive(Deserialize)]
struct CarvedScanReq {
    volume_id: Option<i64>,
    source_id: Option<i64>,
    max_files: Option<usize>,
    max_file_size: Option<usize>,
}

async fn api_carved_scan(
    State(st): State<App>,
    Json(req): Json<CarvedScanReq>,
) -> Result<Json<Value>, ApiErr> {
    let token = st.token.clone();
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let started = std::time::Instant::now();
        let max_files = req.max_files.unwrap_or(500).clamp(1, 5000);
        let mut opts = carve::CarveOpts::default();
        if let Some(m) = req.max_file_size {
            opts.max_file_size = m.clamp(4096, 64 * 1024 * 1024);
        }
        let mut files: Vec<Value> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut volumes_scanned = 0u64;
        let mut volumes_skipped = 0u64;
        let mut scanned_bytes = 0u64;
        let mut total_bytes = 0u64;
        let mut truncated = false;
        'sources: for s in case.db.sources()? {
            if let Some(sid) = req.source_id {
                if s.id != sid {
                    continue;
                }
            }
            if s.state != "ready" {
                continue;
            }
            for vol in case.db.volumes(s.id)? {
                if let Some(vid) = req.volume_id {
                    if vol.id != vid {
                        continue;
                    }
                }
                if vol.luks_meta().is_some() && !case.keys.contains_key(&vol.id) {
                    volumes_skipped += 1;
                    notes.push(format!("skipped locked LUKS volume #{}", vol.id));
                    continue;
                }
                if vol.fs_type == "luks" || vol.fs_type == "unknown" {
                    volumes_skipped += 1;
                    continue;
                }
                if files.len() >= max_files {
                    truncated = true;
                    break 'sources;
                }
                let img = match forcore::image::Image::open(&s.path) {
                    Ok(i) => i,
                    Err(e) => {
                        notes.push(format!("cannot open source #{}: {e:#}", s.id));
                        continue;
                    }
                };
                let view = match ops::open_view_with_key(&img, &vol, case.keys.get(&vol.id)) {
                    Ok(v) => v,
                    Err(e) => {
                        volumes_skipped += 1;
                        notes.push(format!("skipped volume #{}: {e:#}", vol.id));
                        continue;
                    }
                };
                volumes_scanned += 1;
                opts.max_files = max_files - files.len();
                let idx = carve::scan(&view, &opts)?;
                scanned_bytes += idx.scanned_bytes;
                total_bytes += idx.total_bytes;
                truncated = truncated || idx.truncated;
                for h in idx.files {
                    let preview_url = format!(
                        "/api/artifacts/carved/raw?volume_id={}&offset={}&size={}&kind={}&token={}",
                        vol.id, h.offset, h.size, h.ext, token
                    );
                    files.push(json!({
                        "volume_id": vol.id,
                        "source_id": s.id,
                        "kind": h.kind,
                        "ext": h.ext,
                        "offset": h.offset,
                        "size": h.size,
                        "preview_url": preview_url,
                    }));
                }
                if truncated && files.len() >= max_files {
                    break 'sources;
                }
            }
        }
        let out = json!({
            "volumes_scanned": volumes_scanned,
            "volumes_skipped": volumes_skipped,
            "scanned_bytes": scanned_bytes,
            "total_bytes": total_bytes,
            "truncated": truncated,
            "elapsed_ms": started.elapsed().as_millis() as u64,
            "files": files,
            "notes": notes,
        });
        case.last_carved = Some(out.clone());
        Ok(out)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct CarvedQuery {
    volume_id: i64,
    offset: u64,
    size: Option<u64>,
    kind: String,
}

async fn api_carved_info(
    State(st): State<App>,
    Query(q): Query<CarvedQuery>,
) -> Result<Json<Value>, ApiErr> {
    let token = st.token.clone();
    let (q_vol, q_offset, q_size, q_kind) = (q.volume_id, q.offset, q.size, q.kind.clone());
    let (vol, src, key) = run_case(&st, move |case| -> anyhow::Result<_> {
        let (vol, src) = load_volume(case, q_vol)?;
        let key = case.keys.get(&vol.id).cloned();
        Ok((vol, src, key))
    })
    .await?;
    let v = blocking_io(move || {
        let img = forcore::image::Image::open(&src.path)
            .map_err(|e| anyhow::anyhow!("cannot open source: {e:#}"))?;
        let view = ops::open_view_with_key(&img, &vol, key.as_ref())?;
        let want_size = q_size.unwrap_or(0);
        let preview_len = want_size.min(256 * 1024) as usize;
        if preview_len == 0 {
            anyhow::bail!("size is required");
        }
        let preview = read_view_prefix(&view, q_offset, preview_len);
        let (mime, file_type, category) = carved_mime(&q_kind, &preview);
        let is_text = looks_text(&preview);
        let mode = if is_text {
            "text"
        } else if category == "image" {
            "image"
        } else if mime == "application/pdf" {
            "pdf"
        } else {
            "binary"
        };
        let ext = q_kind.trim_start_matches('.').to_ascii_lowercase();
        let preview_url = format!(
            "/api/artifacts/carved/raw?volume_id={}&offset={}&size={}&kind={}&token={}",
            vol.id, q_offset, want_size, ext, token
        );
        Ok(json!({
            "volume_id": vol.id,
            "source_id": src.id,
            "kind": ext,
            "ext": ext,
            "offset": q_offset,
            "size": want_size,
            "mime": mime,
            "file_type": file_type,
            "category": category,
            "mode": mode,
            "truncated": want_size as usize > preview.len(),
            "text": if mode == "text" { Some(String::from_utf8_lossy(&preview).to_string()) } else { None },
            "data_base64": base64::engine::general_purpose::STANDARD.encode(&preview),
            "preview_url": preview_url,
        }))
    })
    .await?;
    Ok(Json(v))
}

async fn api_carved_raw(
    State(st): State<App>,
    Query(q): Query<CarvedQuery>,
) -> Result<Response, ApiErr> {
    let (q_vol, q_offset, q_size, q_kind) = (q.volume_id, q.offset, q.size, q.kind.clone());
    let (vol, src, key) = run_case(&st, move |case| -> anyhow::Result<_> {
        let (vol, src) = load_volume(case, q_vol)?;
        let key = case.keys.get(&vol.id).cloned();
        Ok((vol, src, key))
    })
    .await?;
    let v = blocking_io(move || {
        let img = forcore::image::Image::open(&src.path)
            .map_err(|e| anyhow::anyhow!("cannot open source: {e:#}"))?;
        let view = ops::open_view_with_key(&img, &vol, key.as_ref())?;
        let size = q_size.unwrap_or(64 * 1024 * 1024).clamp(4, 64 * 1024 * 1024) as usize;
        let data = carve::extract_at(&view, q_offset, &q_kind, size)?;
        let (mime, _, _) = carved_mime(&q_kind, &data[..data.len().min(64 * 1024)]);
        let ext = q_kind.trim_start_matches('.').to_ascii_lowercase();
        Ok((data, mime, format!("carved.{ext}")))
    })
    .await?;
    let (bytes, mime, name) = v;
    let mut b = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_DISPOSITION, content_disposition(&name, false));
    let _ = &mut b;
    match b.body(axum::body::Body::from(bytes)) {
        Ok(r) => Ok(r),
        Err(_) => Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response()),
    }
}

#[derive(Deserialize)]
struct CarvedExportReq {
    volume_id: i64,
    offset: u64,
    kind: String,
    dest_dir: String,
    #[serde(default)]
    overwrite: bool,
}

async fn api_carved_export(
    State(st): State<App>,
    Json(req): Json<CarvedExportReq>,
) -> Result<Json<Value>, ApiErr> {
    let v = run_case(&st, move |case| -> anyhow::Result<Value> {
        let (vol, src) = load_volume(case, req.volume_id)?;
        let img = forcore::image::Image::open(&src.path)
            .map_err(|e| anyhow::anyhow!("cannot open source: {e:#}"))?;
        let view = ops::open_view_with_key(&img, &vol, case.keys.get(&vol.id))?;
        let target = carve::export_at(
            &view,
            req.offset,
            &req.kind,
            Path::new(&req.dest_dir),
            req.overwrite,
        )?;
        let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
        Ok(json!({
            "path": target.to_string_lossy(),
            "bytes": bytes,
            "offset": req.offset,
            "kind": req.kind,
        }))
    })
    .await?;
    Ok(Json(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[test]
    fn random_token_is_hex_and_unique() {
        let a = random_token().unwrap();
        let b = random_token().unwrap();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    fn test_app() -> Router {
        let dir = std::env::temp_dir().join(format!(
            "forlite_server_version_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let (events, _) = tokio::sync::broadcast::channel::<String>(4);
        let (shutdown, _) = tokio::sync::watch::channel(false);
        build_router(App {
            cases_dir: dir.join("cases"),
            active: Arc::new(Mutex::new(None)),
            token: Arc::new("test-token".to_string()),
            events,
            shutdown,
            port: 0,
            state_file: dir.join("active.json"),
        })
    }

    #[tokio::test]
    async fn api_version_requires_token_and_works_without_case() {
        let app = test_app();
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/version")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/version")
                    .header("x-forlite-token", "test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let body = axum::body::to_bytes(ok.into_body(), 64 * 1024).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(v["repo"], REPO_URL);

        let query = app
            .oneshot(
                Request::builder()
                    .uri("/api/version?token=test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(query.status(), StatusCode::OK);
    }

    #[test]
    fn version_compare_orders_releases_and_prereleases() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_versions("0.1.1", "0.1.0"), Greater);
        assert_eq!(compare_versions("0.1.0", "0.1.0"), Equal);
        assert_eq!(compare_versions("0.1.0", "0.1.1"), Less);
        assert_eq!(compare_versions("v1.2.3", "1.2.3"), Equal);
        assert_eq!(compare_versions("1.10.0", "1.9.9"), Greater);
        assert_eq!(compare_versions("0.1.1-beta", "0.1.0"), Greater);
        assert_eq!(compare_versions("0.1.0", "0.1.0-beta"), Greater);
        assert_eq!(compare_versions("0.1.0-beta.1", "0.1.0-beta.2"), Less);
    }

    #[tokio::test]
    async fn update_check_is_fail_safe_offline() {
        let v = check_update_from("http://127.0.0.1:1/latest.json", "0.1.0").await;
        assert_eq!(v["ok"], false);
        assert_eq!(v["update_available"], false);
        assert_eq!(v["error"], OFFLINE_UPDATE_MSG);
    }

    #[tokio::test]
    async fn update_check_reads_manifest_and_compares_versions() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let body = r#"{"version":"9.9.9","notes":"test","pub_date":"2026-12-23T00:00:00Z","platforms":{"linux-x86_64":{"signature":"x","url":"https://example.test/Forlite_9.9.9_amd64.AppImage"}}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let endpoint = format!("http://{addr}/latest.json");
        let v = check_update_from(&endpoint, "0.1.0").await;
        let _ = server.await;
        assert_eq!(v["ok"], true);
        assert_eq!(v["update_available"], true);
        assert_eq!(v["latest_version"], "9.9.9");
        assert_eq!(v["notes"], "test");
        assert!(v["url"].as_str().unwrap().ends_with(".AppImage"));
        assert_eq!(
            v["release_url"],
            "https://github.com/andry968/forlite/releases/tag/v9.9.9"
        );
    }
}
