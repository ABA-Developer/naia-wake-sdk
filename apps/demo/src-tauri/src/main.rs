//! NAIA Wake demo for Mac. This file holds the commands that its window, `src/main.js`, calls.
mod session;
mod speech;
mod timestamp;
mod usage;

use std::time::{SystemTime, UNIX_EPOCH};

use naia_wake::Sensitivity;
use serde::Serialize;
use tauri::{AppHandle, Manager, RunEvent, State};

use session::Session;

#[derive(Serialize)]
struct Info {
    version: &'static str,
    commit: &'static str,
    date: &'static str,
}

#[tauri::command(async)]
fn start(app: AppHandle, session: State<'_, Session>, sensitivity: String) -> Result<(), String> {
    let sensitivity = match sensitivity.as_str() {
        "normal" => Sensitivity::Normal,
        "high" => Sensitivity::High,
        _ => return Err("unknown sensitivity".into()),
    };
    session.start(app, sensitivity)
}

#[tauri::command]
fn stop(session: State<'_, Session>) -> Result<(), String> {
    session.stop()
}

#[tauri::command]
fn set_log(session: State<'_, Session>, enabled: bool) {
    session.set_log(enabled);
}

#[tauri::command]
fn info() -> Info {
    Info { version: env!("CARGO_PKG_VERSION"), commit: env!("NAIA_BUILD_COMMIT"), date: env!("NAIA_BUILD_DATE") }
}

/// The only place that writes a file: called only when the user presses "Save log".
#[tauri::command]
fn save_log(app: AppHandle, csv: String) -> Result<String, String> {
    if csv.len() > 1_000_000 {
        return Err("the log is too large".into());
    }
    let folder = app
        .path()
        .download_dir()
        .or_else(|_| app.path().home_dir().map(|h| h.join("Downloads")))
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
    let path = folder.join(format!("naia-wake-log-{}.csv", timestamp::timestamp(seconds)));
    std::fs::write(&path, csv).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

fn main() {
    tauri::Builder::default()
        .manage(Session::default())
        .invoke_handler(tauri::generate_handler![start, stop, set_log, info, save_log])
        .setup(|app| {
            usage::watch(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the app failed to start")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<Session>().shutdown();
            }
        });
}
