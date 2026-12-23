//! Forlite desktop wrapper (Tauri v2).
//!
//! Spawns the bundled `forlite-server` sidecar with `--no-open --port 0
//! --token <random>`, waits for the loopback URL on stdout, then navigates
//! the webview to it. Closing the window exits the app and stops the sidecar.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{Manager, RunEvent, WindowEvent};
use tauri_plugin_shell::process::{CommandChild, CommandEvent};
use tauri_plugin_shell::ShellExt;

type ChildState = Arc<Mutex<Option<CommandChild>>>;

fn random_token() -> String {
    let mut b = [0u8; 16];
    let _ = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[tauri::command]
fn install_mode() -> String {
    if std::env::var_os("APPIMAGE").is_some() {
        "appimage".to_string()
    } else {
        "deb".to_string()
    }
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://github.com/andry968/forlite")
        || url.starts_with("https://andry968.github.io/forlite"))
    {
        return Err("unsupported url".to_string());
    }
    std::process::Command::new("xdg-open")
        .arg(&url)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn stop_sidecar(state: &ChildState) {
    let taken = state.lock().unwrap().take();
    let Some(child) = taken else { return };
    let pid = child.pid();
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    // Give the server a moment to run its graceful shutdown (active.json cleanup).
    let proc_path = std::path::Path::new("/proc").join(pid.to_string());
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(20));
        if !proc_path.exists() {
            return;
        }
    }
    let _ = child.kill();
}

fn main() {
    let child_state: ChildState = Arc::new(Mutex::new(None));
    let setup_state = child_state.clone();
    let exit_state = child_state.clone();

    let app = tauri::Builder::default()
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
        .invoke_handler(tauri::generate_handler![install_mode, open_url])
        .setup(move |app| {
            let token = random_token();
            let parent_pid = std::process::id().to_string();
            let (mut rx, child) = app
                .shell()
                .sidecar("forlite-server")
                .map_err(|e| format!("forlite-server sidecar not found: {e}"))?
                .args([
                    "--no-open",
                    "--port",
                    "0",
                    "--token",
                    &token,
                    "--watch-stdin",
                    "--parent-pid",
                    &parent_pid,
                ])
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
