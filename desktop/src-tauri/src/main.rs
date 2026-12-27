//! Forlite desktop wrapper (Tauri v2).
//!
//! Spawns the bundled `forlite-server` sidecar with `--no-open --port 0
//! --token <random>`, waits for the loopback URL on stdout, then navigates
//! the webview to it. Closing the window exits the app and stops the sidecar.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_shell::process::{CommandChild, CommandEvent};
use tauri_plugin_shell::ShellExt;

type ChildState = Arc<Mutex<Option<CommandChild>>>;

struct SidecarState(ChildState);

// Same updater public key as tauri.conf.json (base64 of the minisign pubkey).
const UPDATER_PUBKEY_B64: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEIyRTZBN0NFODNFMTkzQUEKUldTcWsrR0R6cWZtc3UyS0hBZjAwbFFsOGgrVWlTdm9TT0ZzRVVUMGhKS25RMzIrdEpMd1QzZngK";
const UPDATE_REPO_PREFIX: &str = "https://github.com/andry968/forlite/releases/download/";
const MAX_DEB_BYTES: u64 = 250 * 1024 * 1024;

fn random_token() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| format!("cannot generate random token: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Portable mode keeps cases and MCP state under `<exe dir>/data` when a
/// `portable` marker file sits next to the executable or `FORLITE_PORTABLE=1`.
fn portable_data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    if dir.join("portable").is_file() || std::env::var_os("FORLITE_PORTABLE").is_some_and(|v| v == "1") {
        return Some(dir.join("data"));
    }
    None
}

#[tauri::command]
fn install_mode() -> String {
    #[cfg(not(windows))]
    {
        if std::env::var_os("APPIMAGE").is_some() {
            return "appimage".to_string();
        }
        // Only an installed .deb (/usr/bin/forlite, /usr/lib/...) can self-update
        // via apt-get; a binary from a build tree (target/) opens the release page.
        let installed = std::env::current_exe()
            .ok()
            .map(|p| {
                let s = p.to_string_lossy();
                (s.starts_with("/usr/bin/")
                    || s.starts_with("/usr/lib/")
                    || s.starts_with("/opt/"))
                    && !s.contains("/target/")
            })
            .unwrap_or(false);
        if installed {
            "deb".to_string()
        } else {
            "dev".to_string()
        }
    }
    #[cfg(windows)]
    {
        if portable_data_dir().is_some() {
            return "portable".to_string();
        }
        let installed = std::env::current_exe()
            .ok()
            .map(|p| {
                let s = p.to_string_lossy().to_lowercase();
                !s.contains("\\target\\")
                    && (s.contains("\\programs\\forlite\\")
                        || s.contains("\\appdata\\local\\forlite\\")
                        || s.contains("\\program files"))
            })
            .unwrap_or(false);
        if installed {
            "nsis".to_string()
        } else {
            "dev".to_string()
        }
    }
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://github.com/andry968/forlite")
        || url.starts_with("https://andry968.github.io/forlite"))
    {
        return Err("unsupported url".to_string());
    }
    #[cfg(windows)]
    std::process::Command::new("cmd")
        .args(["/C", "start", "", &url])
        .spawn()
        .map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    std::process::Command::new("xdg-open")
        .arg(&url)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Send SIGTERM (Unix) or kill (other) without blocking the event loop.
fn stop_sidecar(state: &ChildState) {
    let taken = state.lock().unwrap().take();
    let Some(child) = taken else { return };
    #[cfg(unix)]
    {
        let pid = child.pid();
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
        // Reap leftovers off-thread: wait briefly for graceful shutdown, then
        // force-kill. The desktop app itself never sleeps here.
        std::thread::spawn(move || {
            let proc_path = Path::new("/proc").join(pid.to_string());
            for _ in 0..80 {
                std::thread::sleep(Duration::from_millis(25));
                if !proc_path.exists() {
                    return;
                }
            }
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        });
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
}

fn validate_deb_url(url: &str) -> Result<String, String> {
    if !url.starts_with(UPDATE_REPO_PREFIX) {
        return Err("Unsupported update URL.".to_string());
    }
    let name = url.rsplit('/').next().unwrap_or("");
    if !name.ends_with(".deb")
        || name.len() > 160
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '~'))
    {
        return Err("Invalid update package name.".to_string());
    }
    Ok(name.to_string())
}

fn verify_deb_signature(path: &Path, signature_b64: &str, expected_version: &str) -> Result<(), String> {
    use base64::Engine;
    let engine = base64::engine::general_purpose::STANDARD;
    let pub_text = engine
        .decode(UPDATER_PUBKEY_B64)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(|| "Invalid embedded updater public key.".to_string())?;
    let public_key = minisign_verify::PublicKey::decode(&pub_text)
        .map_err(|_| "Invalid embedded updater public key.".to_string())?;
    let sig_text = engine
        .decode(signature_b64.trim())
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(|| "Invalid update signature.".to_string())?;
    let signature = minisign_verify::Signature::decode(&sig_text)
        .map_err(|_| "Invalid update signature.".to_string())?;
    let data = std::fs::read(path).map_err(|e| format!("Cannot read downloaded package: {e}"))?;
    public_key
        .verify(&data, &signature, true)
        .map_err(|_| "Update signature verification failed.".to_string())?;
    // If the signature records a version (Tauri signer --app-version), enforce it.
    if let Some(signed) = signature
        .trusted_comment()
        .split('\t')
        .find_map(|f| f.strip_prefix("version:"))
    {
        let norm = |v: &str| v.trim().trim_start_matches('v').to_string();
        if norm(signed) != norm(expected_version) {
            return Err("Update signature is for a different version.".to_string());
        }
    }
    Ok(())
}

/// Download, verify (minisign), then install a `.deb` with pkexec + apt-get.
/// Success stops the sidecar and schedules a delayed relaunch so the old
/// process releases the single-instance lock before the new one starts.
#[tauri::command]
async fn install_deb_update(
    app: tauri::AppHandle,
    state: tauri::State<'_, SidecarState>,
    url: String,
    signature: String,
    version: String,
) -> Result<(), String> {
    let child_state = state.0.clone();
    #[cfg(not(unix))]
    let _ = &child_state;
    let name = validate_deb_url(&url)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir: PathBuf = std::env::temp_dir().join(format!("forlite-update-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create temp folder: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let deb_path = dir.join(&name);

    let result: Result<(), String> = async {
        let _ = app.emit("deb-update-progress", serde_json::json!({"stage": "downloading", "pct": 0}));
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(300))
            .user_agent(format!("Forlite/{}", version))
            .build()
            .map_err(|e| format!("Cannot start download: {e}"))?;
        let mut resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Download failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Download failed (HTTP {}).", resp.status().as_u16()));
        }
        let total = resp.content_length().unwrap_or(0);
        if total > MAX_DEB_BYTES {
            return Err("Update package is too large.".to_string());
        }
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&deb_path)
            .map_err(|e| format!("Cannot create temp file: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        let mut done: u64 = 0;
        let mut last_pct: i64 = -1;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Download failed: {e}"))?
        {
            done += chunk.len() as u64;
            if done > MAX_DEB_BYTES {
                return Err("Update package is too large.".to_string());
            }
            file.write_all(&chunk)
                .map_err(|e| format!("Cannot write temp file: {e}"))?;
            if total > 0 {
                let pct = ((done.min(total) * 100) / total) as i64;
                if pct != last_pct {
                    last_pct = pct;
                    let _ = app.emit(
                        "deb-update-progress",
                        serde_json::json!({"stage": "downloading", "pct": pct}),
                    );
                }
            }
        }
        let _ = file.sync_all();
        drop(file);

        let _ = app.emit("deb-update-progress", serde_json::json!({"stage": "verifying"}));
        verify_deb_signature(&deb_path, &signature, &version)?;

        #[cfg(unix)]
        {
            let _ = app.emit("deb-update-progress", serde_json::json!({"stage": "waiting"}));
            let install_path = deb_path.clone();
            let status = tauri::async_runtime::spawn_blocking(move || {
                std::process::Command::new("pkexec")
                    .arg("env")
                    .arg("DEBIAN_FRONTEND=noninteractive")
                    .arg("apt-get")
                    .arg("install")
                    .arg("-y")
                    .arg("--")
                    .arg(&install_path)
                    .status()
            })
            .await
            .map_err(|e| format!("Installer task failed: {e}"))?
            .map_err(|e| format!("Cannot run pkexec/apt-get: {e}"))?;
            if !status.success() {
                if status.code() == Some(126) || status.code() == Some(127) {
                    return Err("Administrator permission was cancelled.".to_string());
                }
                return Err(format!(
                    "Installing the update failed (exit code {:?}).",
                    status.code()
                ));
            }

            let _ = app.emit("deb-update-progress", serde_json::json!({"stage": "restarting"}));
            // Stop the sidecar and wait (bounded) for its graceful shutdown so
            // active.json is cleaned before we exit.
            let taken_child = { child_state.lock().unwrap().take() };
            if let Some(child) = taken_child {
                let pid = child.pid();
                unsafe {
                    libc::kill(pid as i32, libc::SIGTERM);
                }
                let proc_path = Path::new("/proc").join(pid.to_string());
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    for _ in 0..80 {
                        if !proc_path.exists() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    unsafe {
                        libc::kill(pid as i32, libc::SIGKILL);
                    }
                })
                .await;
            }
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            // Fixed command (no manifest values): wait for this process to exit
            // and release the single-instance lock, then start the new binary.
            std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg("sleep 0.8; exec \"$0\"")
                .arg(&exe)
                .spawn()
                .map_err(|e| format!("Update installed, but restart failed: {e}"))?;
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(250));
                std::process::exit(0);
            });
            Ok(())
        }
        #[cfg(not(unix))]
        {
            Err(".deb updates are only supported on Linux.".to_string())
        }
    }
    .await;

    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn main() {
    // WebKitGTK's DRM vblank monitor synchronously probes every /dev/dri/card*
    // node on first navigation. On systems where a secondary GPU driver hangs
    // or times out on open (e.g. nouveau), that stalls startup for ~14s and
    // burns CPU. Use the timer-based vblank source instead; the user can still
    // override it from the environment.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_FORCE_VBLANK_TIMER").is_none() {
        std::env::set_var("WEBKIT_FORCE_VBLANK_TIMER", "1");
    }
    let child_state: ChildState = Arc::new(Mutex::new(None));
    let setup_state = child_state.clone();
    let exit_state = child_state.clone();

    let app = tauri::Builder::default()
        .manage(SidecarState(child_state.clone()))
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .invoke_handler(tauri::generate_handler![install_mode, open_url, install_deb_update])
        .setup(move |app| {
            let token = random_token()?;
            let parent_pid = std::process::id().to_string();
            let mut args: Vec<String> = vec![
                "--no-open".into(),
                "--port".into(),
                "0".into(),
                "--token".into(),
                token.clone(),
                "--watch-stdin".into(),
                "--parent-pid".into(),
                parent_pid,
            ];
            if let Some(data) = portable_data_dir() {
                let cases = data.join("cases");
                let _ = std::fs::create_dir_all(&cases);
                let state = data.join("forlite").join("active.json");
                args.push("--cases-dir".into());
                args.push(cases.to_string_lossy().to_string());
                args.push("--state-file".into());
                args.push(state.to_string_lossy().to_string());
            }
            let (mut rx, child) = app
                .shell()
                .sidecar("forlite-server")
                .map_err(|e| format!("forlite-server sidecar not found: {e}"))?
                .args(args)
                .kill_on_drop(false)
                .spawn()?;
            *setup_state.lock().unwrap() = Some(child);

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut navigated = false;
                let mut last_stderr = String::new();
                while let Some(event) = rx.recv().await {
                    match event {
                        CommandEvent::Stdout(line) => {
                            let text = String::from_utf8_lossy(&line);
                            for l in text.lines() {
                                if let Some(url) = l.trim().strip_prefix("open :") {
                                    let url = url.trim();
                                    if let Ok(parsed) = url.parse() {
                                        if let Some(win) = handle.get_webview_window("main") {
                                            let _ = win.navigate(parsed);
                                            let _ = win.show();
                                            let _ = win.set_focus();
                                            navigated = true;
                                        }
                                    }
                                }
                            }
                        }
                        CommandEvent::Stderr(line) => {
                            let text = String::from_utf8_lossy(&line);
                            // Never log the session URL/token.
                            if !text.contains("token=") {
                                last_stderr = text.trim_end().to_string();
                                eprintln!("forlite-server: {}", last_stderr);
                            }
                        }
                        CommandEvent::Terminated(payload) => {
                            if !navigated {
                                eprintln!(
                                    "forlite-server exited before the UI was ready (code {:?}): {}",
                                    payload.code, last_stderr
                                );
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Forlite");

    app.run(move |_handle, event| match event {
        RunEvent::WindowEvent {
            event: WindowEvent::CloseRequested { .. },
            ..
        } => stop_sidecar(&exit_state),
        RunEvent::ExitRequested { .. } | RunEvent::Exit => stop_sidecar(&exit_state),
        _ => {}
    });
}
