pub mod cli;
pub mod pipe;
pub mod presets;
pub mod schedules;
pub mod update;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use pipe::{
    call_long_export, call_pipe, extract_warnings, finalize_batch_export_response, probe_targets,
    resolve_target, ExpectedDocument, LiveTarget,
};
use presets::{
    list_presets, load_preset_from_path, preset_to_rpc_params, save_user_preset, watch_dirs,
    write_preset_to_path, ExportPreset,
};
use schedules::{export_schedules, ScheduleExportResult, ScheduleTable};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

pub struct AppState {
    pub initial_target: Mutex<Option<String>>,
    pub watcher: Mutex<Option<RecommendedWatcher>>,
    pub watched_dirs: Mutex<HashSet<PathBuf>>,
}

#[tauri::command]
fn get_initial_target(state: State<'_, AppState>) -> Option<String> {
    state.initial_target.lock().ok().and_then(|g| g.clone())
}

#[tauri::command]
async fn list_targets() -> Vec<LiveTarget> {
    tauri::async_runtime::spawn_blocking(probe_targets)
        .await
        .unwrap_or_default()
}

#[tauri::command]
async fn get_catalog(target: Option<String>, include_links: Option<bool>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let t = resolve_target(target.as_deref())?;
        let resp = call_pipe(
            &t.meta.pipe_name,
            "export_catalog",
            json!({
                "limit": 2000,
                "include_links": include_links.unwrap_or(false),
                "timeout_ms": 45000
            }),
            45000,
        )?;
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_presets(state: State<'_, AppState>, doc_path: Option<String>) -> Vec<ExportPreset> {
    if let (Ok(mut w_guard), Ok(mut dirs_guard)) =
        (state.watcher.lock(), state.watched_dirs.lock())
    {
        if let Some(ref mut watcher) = *w_guard {
            for dir in watch_dirs(doc_path.as_deref()) {
                if dir.exists() && dirs_guard.insert(dir.clone()) {
                    let _ = watcher.watch(&dir, RecursiveMode::NonRecursive);
                }
            }
        }
    }
    list_presets(doc_path.as_deref())
}

#[tauri::command]
fn get_preset_dirs(doc_path: Option<String>) -> Vec<String> {
    watch_dirs(doc_path.as_deref())
        .into_iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect()
}

#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    let p = Path::new(&path);
    let target = if p.is_file() {
        p.parent().unwrap_or(p)
    } else {
        p
    };
    if !target.exists() {
        std::fs::create_dir_all(target)
            .map_err(|e| format!("Failed creating '{}': {}", target.display(), e))?;
    }
    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(target)
            .spawn()
            .map_err(|e| format!("Failed opening Explorer: {}", e))?;
    }
    #[cfg(not(windows))]
    {
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("Failed opening folder: {}", e))?;
    }
    Ok(())
}

#[tauri::command]
fn save_preset(preset: ExportPreset) -> Result<ExportPreset, String> {
    save_user_preset(&preset)
}

#[tauri::command]
fn import_preset_file(path: String) -> Result<ExportPreset, String> {
    let loaded = load_preset_from_path(Path::new(&path))?;
    save_user_preset(&loaded)
}

#[tauri::command]
fn export_preset_file(preset: ExportPreset, path: String) -> Result<(), String> {
    write_preset_to_path(&preset, Path::new(&path))
}

#[tauri::command]
async fn run_batch_export(
    target: Option<String>,
    preset: ExportPreset,
    out_dir: String,
    selected_ids: Vec<i64>,
    expected_document: Option<ExpectedDocument>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let t = resolve_target(target.as_deref())?;
        let mut params = preset_to_rpc_params(&preset, &out_dir, &selected_ids, false);
        if let Some(doc) = expected_document {
            if let Some(obj) = params.as_object_mut() {
                obj.insert("expected_document".to_string(), json!(doc));
            }
        }
        let resp = call_long_export(&t.meta.pipe_name, "batch_export", params)?;
        Ok(finalize_batch_export_response(&resp))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn run_schedules_export(
    target: Option<String>,
    preset: ExportPreset,
    out_dir: String,
    selected_ids: Vec<i64>,
    expected_document: Option<ExpectedDocument>,
) -> Result<ScheduleExportResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let t = resolve_target(target.as_deref())?;
        let mut params = json!({ "ids": selected_ids });
        if let Some(doc) = expected_document {
            if let Some(obj) = params.as_object_mut() {
                obj.insert("expected_document".to_string(), json!(doc));
            }
        }
        let resp = match call_long_export(&t.meta.pipe_name, "export_schedules_data", params) {
            Ok(r) => r,
            Err(err) => {
                if (t.source_bridge == "bimmux" || t.source_bridge == "bimpipe")
                    && (err.to_lowercase().contains("unknown")
                        || err.to_lowercase().contains("method")
                        || err.to_lowercase().contains("not found"))
                {
                    return Err(
                        "Connected to bimmux daemon without schedule table API. Install & restart Revit with Bimplot.RevitBridge to export native XLSX / CSV / TXT / MD schedules."
                            .to_string(),
                    );
                }
                return Err(err);
            }
        };
        let scheds_val = resp
            .pointer("/result/schedules")
            .cloned()
            .unwrap_or(Value::Array(Vec::new()));
        let tables: Vec<ScheduleTable> = serde_json::from_value(scheds_val)
            .map_err(|e| format!("Failed parsing schedule data from Revit: {}", e))?;
        let mut result = export_schedules(
            &tables,
            &preset.schedule_formats,
            &preset.schedules,
            Path::new(&out_dir),
            preset.folder_by_format,
            preset.zip,
        )?;
        let (warn_failures, warn_notices) = extract_warnings(&resp);
        if !warn_failures.is_empty() || !warn_notices.is_empty() {
            result.failures.extend(warn_failures);
            result.notices.extend(warn_notices);
            result.failed_count = result.failures.len();
        }
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn default_out_dir(doc_path: Option<String>) -> String {
    let base = doc_path
        .as_deref()
        .and_then(|p| Path::new(p).parent())
        .filter(|p| p.exists())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| {
            std::env::var("USERPROFILE")
                .map(|u| PathBuf::from(u).join("Documents"))
                .unwrap_or_else(|_| PathBuf::from("."))
        });
    let date = today_ymd();
    base.join("OUT").join(date).to_string_lossy().to_string()
}

fn today_ymd() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}", year, m, d)
}

fn start_preset_watcher(app: &AppHandle) -> (Option<RecommendedWatcher>, HashSet<PathBuf>) {
    presets::ensure_default_presets();
    let mut watched = HashSet::new();
    let handle = app.clone();
    let Ok(mut watcher) = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        if res.is_ok() {
            let _ = handle.emit("presets-changed", ());
        }
    }) else {
        return (None, watched);
    };

    for dir in watch_dirs(None) {
        if dir.exists() && watcher.watch(&dir, RecursiveMode::NonRecursive).is_ok() {
            watched.insert(dir);
        }
    }
    (Some(watcher), watched)
}

#[tauri::command]
fn get_app_version() -> String {
    update::CURRENT_VERSION.to_string()
}

#[tauri::command]
async fn check_update(force: Option<bool>) -> update::UpdateCheckStatus {
    let f = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || update::check_for_update(f, None))
        .await
        .unwrap_or_else(|e| update::UpdateCheckStatus {
            current_version: update::CURRENT_VERSION.to_string(),
            latest_version: None,
            update_available: false,
            release_url: None,
            from_cache: false,
            revit_pending: Vec::new(),
            error: Some(e.to_string()),
        })
}

#[tauri::command]
async fn install_update(version: Option<String>) -> Result<update::UpdateInstallResult, String> {
    let args = update::UpdateArgs {
        version,
        ..update::UpdateArgs::default()
    };
    tauri::async_runtime::spawn_blocking(move || update::install_update(&args))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn restart_app(app: AppHandle, target: Option<String>) -> Result<(), String> {
    update::spawn_restarted_gui(target.as_deref())?;
    app.exit(0);
    Ok(())
}

pub fn run_gui(initial_target: Option<String>) {
    update::cleanup_stale_old_files();
    let _ = update::apply_pending_revit_dlls();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState {
            initial_target: Mutex::new(initial_target),
            watcher: Mutex::new(None),
            watched_dirs: Mutex::new(HashSet::new()),
        })
        .setup(|app| {
            let (w, dirs) = start_preset_watcher(app.handle());
            let state = app.state::<AppState>();
            if let Ok(mut guard) = state.watcher.lock() {
                *guard = w;
            }
            if let Ok(mut dguard) = state.watched_dirs.lock() {
                *dguard = dirs;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_target,
            list_targets,
            get_catalog,
            get_presets,
            get_preset_dirs,
            save_preset,
            import_preset_file,
            export_preset_file,
            run_batch_export,
            run_schedules_export,
            default_out_dir,
            open_folder,
            get_app_version,
            check_update,
            install_update,
            restart_app
        ])
        .run(tauri::generate_context!())
        .expect("error while running bimplot Tauri application");
}
