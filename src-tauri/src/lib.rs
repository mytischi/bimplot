pub mod cli;
pub mod pipe;
pub mod presets;
pub mod schedules;
pub mod update;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use pipe::{
    attach_export_options, call_long_export_raw, call_pipe, cancelled_batch_export_result,
    ensure_on_conflict_supported, extract_warnings, finalize_batch_export_response, probe_targets,
    resolve_target, send_cancel_export, ExpectedDocument, LiveTarget, OnConflict,
    CAP_CANCEL_EXPORT, CAP_ON_CONFLICT,
};
use presets::{
    list_presets, load_preset_from_path, preset_to_rpc_params, save_user_preset, watch_dirs,
    write_preset_to_path, ExportPreset,
};
use schedules::{
    cancelled_schedule_export_result, check_schedule_conflicts, default_zip_path, export_schedules,
    resolve_zip_path, zip_files, ScheduleCatalogItem, ScheduleExportResult, ScheduleTable,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConflictCheckResult {
    pub existing: Vec<String>,
    pub planned_count: usize,
    pub can_rename: bool,
    pub cancelled: bool,
}

struct ActiveExportEntry {
    token: u64,
    cancelled: Arc<AtomicBool>,
    pipe_name: Option<String>,
    can_cancel_bridge: bool,
    local_cancellable: bool,
}

#[derive(Default)]
pub struct ExportRegistry {
    next_token: AtomicU64,
    entries: Mutex<HashMap<String, ActiveExportEntry>>,
}

pub struct ActiveExportGuard {
    registry: Option<Arc<ExportRegistry>>,
    export_id: Option<String>,
    token: u64,
    flag: Arc<AtomicBool>,
}

impl ActiveExportGuard {
    pub fn flag(&self) -> &AtomicBool {
        &self.flag
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Atomically binds the resolved Revit pipe to this running export and returns
    /// whether a cancel request already arrived before the RPC was sent.
    pub fn set_target(
        &self,
        pipe_name: String,
        can_cancel_bridge: bool,
        local_cancellable: bool,
    ) -> bool {
        if let (Some(reg), Some(id)) = (&self.registry, &self.export_id) {
            if let Ok(mut guard) = reg.entries.lock() {
                if let Some(entry) = guard.get_mut(id) {
                    if entry.token == self.token {
                        entry.pipe_name = Some(pipe_name);
                        entry.can_cancel_bridge = can_cancel_bridge;
                        entry.local_cancellable = local_cancellable;
                        return entry.cancelled.load(Ordering::SeqCst);
                    }
                }
            }
        }
        self.flag.load(Ordering::SeqCst)
    }
}

impl Drop for ActiveExportGuard {
    fn drop(&mut self) {
        if let (Some(reg), Some(id)) = (&self.registry, &self.export_id) {
            if let Ok(mut guard) = reg.entries.lock() {
                if guard.get(id).map(|e| e.token) == Some(self.token) {
                    guard.remove(id);
                }
            }
        }
    }
}

impl ExportRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(self: &Arc<Self>, export_id: Option<&str>) -> ActiveExportGuard {
        let flag = Arc::new(AtomicBool::new(false));
        let cleaned = export_id.map(str::trim).filter(|s| !s.is_empty());
        let Some(id) = cleaned else {
            return ActiveExportGuard {
                registry: None,
                export_id: None,
                token: 0,
                flag,
            };
        };

        let token = self.next_token.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut guard) = self.entries.lock() {
            guard.insert(
                id.to_string(),
                ActiveExportEntry {
                    token,
                    cancelled: Arc::clone(&flag),
                    pipe_name: None,
                    can_cancel_bridge: false,
                    local_cancellable: true,
                },
            );
        }

        ActiveExportGuard {
            registry: Some(Arc::clone(self)),
            export_id: Some(id.to_string()),
            token,
            flag,
        }
    }

    pub fn active_count(&self) -> usize {
        self.entries.lock().map(|g| g.len()).unwrap_or(0)
    }

    fn is_active(&self, export_id: &str) -> bool {
        self.entries
            .lock()
            .map(|g| g.contains_key(export_id))
            .unwrap_or(false)
    }

    fn cancel_local(&self, export_id: &str) -> (bool, Option<(String, bool)>, bool) {
        let Ok(guard) = self.entries.lock() else {
            return (false, None, false);
        };
        if let Some(entry) = guard.get(export_id) {
            entry.cancelled.store(true, Ordering::SeqCst);
            let target = entry
                .pipe_name
                .as_ref()
                .map(|p| (p.clone(), entry.can_cancel_bridge));
            (true, target, entry.local_cancellable)
        } else {
            (false, None, false)
        }
    }
}

pub struct AppState {
    pub initial_target: Mutex<Option<String>>,
    pub watcher: Mutex<Option<RecommendedWatcher>>,
    pub watched_dirs: Mutex<HashSet<PathBuf>>,
    pub exports: Arc<ExportRegistry>,
}

pub fn out_dir_has_token(out_dir: &str) -> bool {
    if let Some(open) = out_dir.find('{') {
        out_dir[open + 1..].contains('}')
    } else {
        false
    }
}

pub fn dir_is_missing_or_empty(path: &Path) -> bool {
    if !path.exists() {
        return true;
    }
    if !path.is_dir() {
        return false;
    }
    std::fs::read_dir(path)
        .map(|mut it| it.next().is_none())
        .unwrap_or(false)
}

pub fn should_skip_conflict_rpc(out_dir: &str, make_zip: bool) -> bool {
    if out_dir_has_token(out_dir) {
        return false;
    }
    if !dir_is_missing_or_empty(Path::new(out_dir)) {
        return false;
    }
    if make_zip && default_zip_path(Path::new(out_dir)).exists() {
        return false;
    }
    true
}

#[allow(clippy::too_many_arguments)]
pub fn check_export_conflicts_sync(
    guard: ActiveExportGuard,
    target: Option<&str>,
    preset: &ExportPreset,
    out_dir: &str,
    selected_ids: &[i64],
    expected_document: Option<ExpectedDocument>,
    export_id: Option<&str>,
    schedule_items: Option<&[ScheduleCatalogItem]>,
) -> Result<ConflictCheckResult, String> {
    if preset.scope.eq_ignore_ascii_case("schedules") {
        let items: Vec<ScheduleCatalogItem> = match schedule_items {
            Some(list) if !selected_ids.is_empty() => {
                let wanted: HashSet<i64> = selected_ids.iter().copied().collect();
                list.iter()
                    .filter(|item| wanted.contains(&item.id))
                    .cloned()
                    .collect()
            }
            Some(list) => list.to_vec(),
            None => Vec::new(),
        };
        let (existing, planned_count) = check_schedule_conflicts(
            &items,
            &preset.schedule_formats,
            &preset.schedules,
            Path::new(out_dir),
            preset.folder_by_format,
            preset.zip,
        );
        return Ok(ConflictCheckResult {
            existing,
            planned_count,
            can_rename: true,
            cancelled: false,
        });
    }

    let t = resolve_target(target)?;
    let can_rename = t.has_capability(CAP_ON_CONFLICT);
    let can_cancel = t.has_capability(CAP_CANCEL_EXPORT);

    if guard.set_target(t.meta.pipe_name.clone(), can_cancel, false) {
        return Ok(ConflictCheckResult {
            existing: Vec::new(),
            planned_count: 0,
            can_rename,
            cancelled: true,
        });
    }

    if should_skip_conflict_rpc(out_dir, preset.zip) {
        return Ok(ConflictCheckResult {
            existing: Vec::new(),
            planned_count: 0,
            can_rename,
            cancelled: false,
        });
    }

    let mut params = preset_to_rpc_params(preset, out_dir, selected_ids, true);
    attach_export_options(&mut params, Some(OnConflict::Replace), export_id);
    if let Some(doc) = expected_document {
        if let Some(obj) = params.as_object_mut() {
            obj.insert("expected_document".to_string(), json!(doc));
        }
    }

    let resp = match call_long_export_raw(&t.meta.pipe_name, "batch_export", params) {
        Ok(r) => r,
        Err(err) if err.is_cancelled() => {
            return Ok(ConflictCheckResult {
                existing: Vec::new(),
                planned_count: 0,
                can_rename,
                cancelled: true,
            });
        }
        Err(err) => return Err(err.message),
    };

    if resp
        .pointer("/result/cancelled")
        .and_then(Value::as_bool)
        == Some(true)
        || guard.is_cancelled()
    {
        return Ok(ConflictCheckResult {
            existing: Vec::new(),
            planned_count: 0,
            can_rename,
            cancelled: true,
        });
    }

    let planned = resp.pointer("/result/planned").and_then(Value::as_array);
    let planned_count = resp
        .pointer("/result/planned_count")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or_else(|| planned.map(Vec::len).unwrap_or(0));

    let mut existing = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(items) = planned {
        for item in items {
            if let Some(p) = item.get("path").and_then(Value::as_str) {
                if !p.is_empty() && Path::new(p).exists() {
                    let key = p.replace('/', "\\").to_lowercase();
                    if seen.insert(key) {
                        existing.push(p.to_string());
                    }
                }
            }
        }
    }

    if preset.zip {
        let effective_out = resp
            .pointer("/result/out_dir")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(out_dir);
        let zp = default_zip_path(Path::new(effective_out));
        if zp.exists() {
            let zp_str = zp.to_string_lossy().to_string();
            let key = zp_str.replace('/', "\\").to_lowercase();
            if seen.insert(key) {
                existing.push(zp_str);
            }
        }
    }

    Ok(ConflictCheckResult {
        existing,
        planned_count,
        can_rename,
        cancelled: false,
    })
}

pub fn disable_bridge_zip(params: &mut Value) {
    if let Some(post) = params.get_mut("post").and_then(Value::as_object_mut) {
        post.insert("zip".to_string(), json!(false));
    }
}

/// Packs exported batch files into `<out_dir>/<folder>.zip` on the Rust side so Pack ZIP
/// works reliably across all bridge versions (including older bridges still loaded in Revit),
/// keeps the archive inside the chosen output folder, and never zips unrelated files.
pub fn apply_batch_export_zip(
    res: &mut Value,
    make_zip: bool,
    fallback_out_dir: &str,
    on_conflict: OnConflict,
    cancel_flag: Option<&AtomicBool>,
) {
    if !make_zip {
        return;
    }
    let Some(obj) = res.as_object_mut() else {
        return;
    };
    if obj.get("dry_run").and_then(Value::as_bool) == Some(true)
        || obj.get("cancelled").and_then(Value::as_bool) == Some(true)
    {
        return;
    }
    if cancel_flag
        .map(|f| f.load(Ordering::SeqCst))
        .unwrap_or(false)
    {
        obj.insert("cancelled".to_string(), json!(true));
        obj.insert("zip_path".to_string(), Value::Null);
        return;
    }
    let exported_count = obj
        .get("exported_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if exported_count == 0 {
        return;
    }

    let effective_out = obj
        .get("out_dir")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_out_dir)
        .to_string();
    let out_path = Path::new(&effective_out);

    let mut files_to_zip: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(exported) = obj.get("exported").and_then(Value::as_array) {
        for item in exported {
            if let Some(p) = item.get("path").and_then(Value::as_str) {
                if !p.is_empty() && Path::new(p).is_file() {
                    let key = p.replace('/', "\\").to_lowercase();
                    if seen.insert(key) {
                        files_to_zip.push(p.to_string());
                    }
                }
            }
        }
    }
    if let Some(aux) = obj.get("auxiliary_files").and_then(Value::as_array) {
        for item in aux {
            if let Some(p) = item.as_str() {
                if !p.is_empty() && Path::new(p).is_file() {
                    let key = p.replace('/', "\\").to_lowercase();
                    if seen.insert(key) {
                        files_to_zip.push(p.to_string());
                    }
                }
            }
        }
    }

    let push_zip_failure = |obj: &mut serde_json::Map<String, Value>, message: String| {
        obj.insert("zip_path".to_string(), Value::Null);
        let failures = obj
            .entry("failures".to_string())
            .or_insert_with(|| json!([]));
        if let Some(arr) = failures.as_array_mut() {
            arr.push(json!({ "format": "zip", "message": message }));
        }
        let prev_failed = obj
            .get("failed_count")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        obj.insert("failed_count".to_string(), json!(prev_failed + 1));
    };

    if files_to_zip.is_empty() {
        push_zip_failure(
            obj,
            "No exported files were found on disk to pack into ZIP.".to_string(),
        );
        return;
    }

    let (zip_path, zip_renamed) = resolve_zip_path(out_path, on_conflict);
    match zip_files(out_path, &files_to_zip, &zip_path) {
        Ok(()) => {
            obj.insert(
                "zip_path".to_string(),
                json!(zip_path.to_string_lossy().to_string()),
            );
            if on_conflict == OnConflict::Rename && zip_renamed {
                let zname = zip_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("export.zip");
                let notices = obj
                    .entry("notices".to_string())
                    .or_insert_with(|| json!([]));
                if let Some(arr) = notices.as_array_mut() {
                    arr.push(json!(format!(
                        "Kept existing archive: saved ZIP as '{}'.",
                        zname
                    )));
                }
            }
        }
        Err(e) => {
            push_zip_failure(
                obj,
                format!("Failed creating '{}': {}", zip_path.display(), e),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_batch_export_sync(
    guard: ActiveExportGuard,
    target: Option<&str>,
    preset: &ExportPreset,
    out_dir: &str,
    selected_ids: &[i64],
    expected_document: Option<ExpectedDocument>,
    on_conflict: OnConflict,
    export_id: Option<&str>,
) -> Result<Value, String> {
    let t = resolve_target(target)?;
    ensure_on_conflict_supported(&t, on_conflict)?;
    let can_cancel = t.has_capability(CAP_CANCEL_EXPORT);

    if guard.set_target(t.meta.pipe_name.clone(), can_cancel, false) {
        return Ok(cancelled_batch_export_result(out_dir));
    }

    let mut params = preset_to_rpc_params(preset, out_dir, selected_ids, false);
    if preset.zip {
        disable_bridge_zip(&mut params);
    }
    attach_export_options(&mut params, Some(on_conflict), export_id);
    if let Some(doc) = expected_document {
        if let Some(obj) = params.as_object_mut() {
            obj.insert("expected_document".to_string(), json!(doc));
        }
    }

    match call_long_export_raw(&t.meta.pipe_name, "batch_export", params) {
        Ok(resp) => {
            let mut result = finalize_batch_export_response(&resp);
            apply_batch_export_zip(&mut result, preset.zip, out_dir, on_conflict, Some(guard.flag()));
            Ok(result)
        }
        Err(err) if err.is_cancelled() => Ok(cancelled_batch_export_result(out_dir)),
        Err(err) => Err(err.message),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_schedules_export_sync(
    guard: ActiveExportGuard,
    target: Option<&str>,
    preset: &ExportPreset,
    out_dir: &str,
    selected_ids: &[i64],
    expected_document: Option<ExpectedDocument>,
    on_conflict: OnConflict,
    export_id: Option<&str>,
) -> Result<ScheduleExportResult, String> {
    let t = resolve_target(target)?;
    let can_cancel = t.has_capability(CAP_CANCEL_EXPORT);

    if guard.set_target(t.meta.pipe_name.clone(), can_cancel, true) {
        return Ok(cancelled_schedule_export_result(Path::new(out_dir)));
    }

    let mut params = json!({ "ids": selected_ids });
    attach_export_options(&mut params, None, export_id);
    if let Some(doc) = expected_document {
        if let Some(obj) = params.as_object_mut() {
            obj.insert("expected_document".to_string(), json!(doc));
        }
    }

    let resp = match call_long_export_raw(&t.meta.pipe_name, "export_schedules_data", params) {
        Ok(r) => r,
        Err(err) if err.is_cancelled() => {
            return Ok(cancelled_schedule_export_result(Path::new(out_dir)));
        }
        Err(err) => {
            let msg = err.message;
            if (t.source_bridge == "bimmux" || t.source_bridge == "bimpipe")
                && (msg.to_lowercase().contains("unknown")
                    || msg.to_lowercase().contains("method")
                    || msg.to_lowercase().contains("not found"))
            {
                return Err(
                    "Connected to bimmux daemon without schedule table API. Install & restart Revit with Bimplot.RevitBridge to export native XLSX / CSV / TXT / MD schedules."
                        .to_string(),
                );
            }
            return Err(msg);
        }
    };

    if guard.is_cancelled() {
        return Ok(cancelled_schedule_export_result(Path::new(out_dir)));
    }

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
        Path::new(out_dir),
        preset.folder_by_format,
        preset.zip,
        on_conflict,
        Some(guard.flag()),
    )?;
    let (warn_failures, warn_notices) = extract_warnings(&resp);
    if !warn_failures.is_empty() || !warn_notices.is_empty() {
        result.failures.extend(warn_failures);
        result.notices.extend(warn_notices);
        result.failed_count = result.failures.len();
    }
    Ok(result)
}

pub fn cancel_export_sync(
    registry: &ExportRegistry,
    target: Option<&str>,
    export_id: &str,
) -> Result<bool, String> {
    let id = export_id.trim();
    if id.is_empty() {
        return Ok(false);
    }

    let (found_local, registered_target, local_cancellable) = registry.cancel_local(id);

    let target_pipe = match registered_target {
        Some(pair) => Some(pair),
        None if found_local => {
            // Export has not bound a Revit pipe yet; the local flag will abort it before any RPC.
            return Ok(true);
        }
        None => resolve_target(target).ok().map(|t| {
            let can_cancel = t.has_capability(CAP_CANCEL_EXPORT);
            (t.meta.pipe_name, can_cancel)
        }),
    };

    if let Some((pipe_name, can_cancel_bridge)) = target_pipe {
        if can_cancel_bridge {
            let mut reply = send_cancel_export(&pipe_name, id);
            // The cancel can overtake the export request on its own connection. Ask again
            // while this export is still registered here, so that the click is not lost.
            let mut retries = 10;
            while found_local && retries > 0 && matches!(reply, Ok(false)) && registry.is_active(id)
            {
                std::thread::sleep(Duration::from_millis(200));
                reply = send_cancel_export(&pipe_name, id);
                retries -= 1;
            }
            match reply {
                Ok(bridge_cancelled) => {
                    return Ok(bridge_cancelled || (found_local && local_cancellable));
                }
                Err(err) => {
                    if found_local && local_cancellable {
                        return Ok(true);
                    }
                    if !found_local {
                        return Err(err.message);
                    }
                    return Ok(false);
                }
            }
        }
    }

    Ok(found_local && local_cancellable)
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
#[allow(clippy::too_many_arguments)]
async fn check_export_conflicts(
    state: State<'_, AppState>,
    target: Option<String>,
    preset: ExportPreset,
    out_dir: String,
    selected_ids: Vec<i64>,
    expected_document: Option<ExpectedDocument>,
    export_id: Option<String>,
    schedule_items: Option<Vec<ScheduleCatalogItem>>,
) -> Result<ConflictCheckResult, String> {
    let guard = state.exports.register(export_id.as_deref());
    tauri::async_runtime::spawn_blocking(move || {
        check_export_conflicts_sync(
            guard,
            target.as_deref(),
            &preset,
            &out_dir,
            &selected_ids,
            expected_document,
            export_id.as_deref(),
            schedule_items.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn run_batch_export(
    state: State<'_, AppState>,
    target: Option<String>,
    preset: ExportPreset,
    out_dir: String,
    selected_ids: Vec<i64>,
    expected_document: Option<ExpectedDocument>,
    on_conflict: Option<String>,
    export_id: Option<String>,
) -> Result<Value, String> {
    let conflict_mode = OnConflict::from_param(on_conflict.as_deref());
    let guard = state.exports.register(export_id.as_deref());
    tauri::async_runtime::spawn_blocking(move || {
        run_batch_export_sync(
            guard,
            target.as_deref(),
            &preset,
            &out_dir,
            &selected_ids,
            expected_document,
            conflict_mode,
            export_id.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn run_schedules_export(
    state: State<'_, AppState>,
    target: Option<String>,
    preset: ExportPreset,
    out_dir: String,
    selected_ids: Vec<i64>,
    expected_document: Option<ExpectedDocument>,
    on_conflict: Option<String>,
    export_id: Option<String>,
) -> Result<ScheduleExportResult, String> {
    let conflict_mode = OnConflict::from_param(on_conflict.as_deref());
    let guard = state.exports.register(export_id.as_deref());
    tauri::async_runtime::spawn_blocking(move || {
        run_schedules_export_sync(
            guard,
            target.as_deref(),
            &preset,
            &out_dir,
            &selected_ids,
            expected_document,
            conflict_mode,
            export_id.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn cancel_export(
    state: State<'_, AppState>,
    target: Option<String>,
    export_id: String,
) -> Result<bool, String> {
    let registry = Arc::clone(&state.exports);
    tauri::async_runtime::spawn_blocking(move || {
        cancel_export_sync(&registry, target.as_deref(), &export_id)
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
            exports: Arc::new(ExportRegistry::new()),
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
            check_export_conflicts,
            run_batch_export,
            run_schedules_export,
            cancel_export,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LIB_TEST_SEQ: AtomicUsize = AtomicUsize::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bimplot_lib_{}_{}_{}",
            label,
            std::process::id(),
            LIB_TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn skip_conflict_rpc_checks_tokens_dir_emptiness_and_zip() {
        let dir = temp_dir("skip_rpc");
        let dir_str = dir.to_string_lossy().to_string();

        // Missing folder, no zip -> skip
        assert!(should_skip_conflict_rpc(&dir_str, false));
        assert!(should_skip_conflict_rpc(&dir_str, true));

        // Token in out_dir -> never skip
        assert!(out_dir_has_token(r"D:\OUT\{Date}"));
        assert!(!out_dir_has_token(r"D:\OUT\2026-12-25"));
        assert!(!should_skip_conflict_rpc(r"D:\OUT\{Date}", false));

        // Empty folder -> skip; once zip exists inside folder, folder is non-empty -> never skip
        std::fs::create_dir_all(&dir).unwrap();
        assert!(should_skip_conflict_rpc(&dir_str, false));
        assert!(should_skip_conflict_rpc(&dir_str, true));
        let zp = default_zip_path(&dir);
        std::fs::write(&zp, b"zip").unwrap();
        assert!(!should_skip_conflict_rpc(&dir_str, true));
        let _ = std::fs::remove_file(&zp);

        // Non-empty folder -> never skip
        std::fs::write(dir.join("existing.pdf"), b"pdf").unwrap();
        assert!(!should_skip_conflict_rpc(&dir_str, false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_batch_export_zip_packs_exported_and_auxiliary_files_inside_out_dir() {
        let dir = temp_dir("batch_zip");
        let dwg_dir = dir.join("DWG");
        std::fs::create_dir_all(&dwg_dir).unwrap();
        let main_dwg = dwg_dir.join("A-101.dwg");
        let xref_img = dwg_dir.join("logo.png");
        let unrelated = dir.join("notes.txt");
        std::fs::write(&main_dwg, b"dwg-bytes").unwrap();
        std::fs::write(&xref_img, b"png-bytes").unwrap();
        std::fs::write(&unrelated, b"ignore-me").unwrap();

        let dir_str = dir.to_string_lossy().to_string();
        let mut res = json!({
            "out_dir": dir_str,
            "dry_run": false,
            "cancelled": false,
            "exported_count": 1,
            "failed_count": 0,
            "failures": [],
            "notices": [],
            "exported": [{ "format": "dwg", "path": main_dwg.to_string_lossy() }],
            "auxiliary_files": [xref_img.to_string_lossy()]
        });

        apply_batch_export_zip(&mut res, true, &dir_str, OnConflict::Replace, None);
        let expected_zip = default_zip_path(&dir);
        assert_eq!(
            res["zip_path"].as_str(),
            Some(expected_zip.to_string_lossy().as_ref())
        );
        assert!(expected_zip.exists());
        assert_eq!(res["failed_count"], json!(0));

        let f = std::fs::File::open(&expected_zip).unwrap();
        let mut archive = zip::ZipArchive::new(f).unwrap();
        assert_eq!(archive.len(), 2);
        assert!(archive.by_name("DWG/A-101.dwg").is_ok());
        assert!(archive.by_name("DWG/logo.png").is_ok());
        drop(archive);

        // Rename mode preserves existing archive and creates _2.zip inside out_dir
        let mut res2 = json!({
            "out_dir": dir_str,
            "dry_run": false,
            "cancelled": false,
            "exported_count": 1,
            "failed_count": 0,
            "failures": [],
            "notices": [],
            "exported": [{ "format": "dwg", "path": main_dwg.to_string_lossy() }]
        });
        apply_batch_export_zip(&mut res2, true, &dir_str, OnConflict::Rename, None);
        let zip2 = res2["zip_path"].as_str().unwrap();
        assert!(zip2.ends_with("_2.zip"), "zip2={zip2}");
        assert!(Path::new(zip2).parent() == Some(dir.as_path()));
        assert!(Path::new(zip2).exists());
        assert!(!res2["notices"].as_array().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_registry_cleans_up_on_drop() {
        let reg = Arc::new(ExportRegistry::new());
        assert_eq!(reg.active_count(), 0);
        {
            let guard = reg.register(Some("exp-1"));
            assert_eq!(reg.active_count(), 1);
            assert!(!guard.is_cancelled());
            let (found, _, _) = reg.cancel_local("exp-1");
            assert!(found);
            assert!(guard.is_cancelled());
        }
        assert_eq!(reg.active_count(), 0);
    }
}
