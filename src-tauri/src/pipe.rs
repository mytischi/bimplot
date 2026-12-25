use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const LONG_EXPORT_TIMEOUT_MS: u64 = 21_600_000;
pub const EXPORT_START_TIMEOUT_MS: u64 = 60_000;
pub const CANCEL_CONNECT_TIMEOUT_MS: u64 = 5_000;

pub const CAP_ON_CONFLICT: &str = "on_conflict";
pub const CAP_CANCEL_EXPORT: &str = "cancel_export";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum OnConflict {
    #[default]
    Replace,
    Rename,
}

impl OnConflict {
    pub fn as_str(self) -> &'static str {
        match self {
            OnConflict::Replace => "replace",
            OnConflict::Rename => "rename",
        }
    }

    /// Parses a request param where absent or unknown values fall back to `replace`.
    pub fn from_param(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some(s) if s.eq_ignore_ascii_case("rename") => OnConflict::Rename,
            _ => OnConflict::Replace,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeError {
    pub code: Option<String>,
    pub message: String,
}

impl PipeError {
    pub fn transport(message: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.code
            .as_deref()
            .map(|c| c.eq_ignore_ascii_case("CANCELLED"))
            .unwrap_or(false)
    }
}

impl fmt::Display for PipeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportFailure {
    pub format: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExpectedDocument {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceMeta {
    pub schema_version: Option<String>,
    pub pid: u32,
    pub pipe_name: String,
    pub bridge: Option<String>,
    pub daemon_version: Option<String>,
    pub target_framework: Option<String>,
    pub revit_version: Option<String>,
    pub revit_build: Option<String>,
    pub revit_name: Option<String>,
    pub started_at: Option<String>,
    pub initialized: Option<bool>,
    pub active_document: Option<String>,
    pub open_documents: Option<Vec<String>>,
    pub open_documents_count: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveTarget {
    pub meta: InstanceMeta,
    pub alive: bool,
    pub ping_ms: Option<f64>,
    pub live_initialized: Option<bool>,
    pub live_active_document: Option<String>,
    pub source_bridge: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

impl LiveTarget {
    pub fn has_capability(&self, cap: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case(cap))
    }
}

pub fn ensure_on_conflict_supported(
    target: &LiveTarget,
    on_conflict: OnConflict,
) -> Result<(), String> {
    if on_conflict == OnConflict::Rename && !target.has_capability(CAP_ON_CONFLICT) {
        return Err(
            "Update the bimplot bridge in Revit to keep existing files (rename mode). This Revit session uses an older bridge that would overwrite existing files."
                .to_string(),
        );
    }
    Ok(())
}

fn instance_dirs() -> Vec<(&'static str, PathBuf)> {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    let root = PathBuf::from(local);
    vec![
        ("bimplot", root.join("bimplot").join("instances")),
        ("bimmux", root.join("bimmux").join("instances")),
        ("bimpipe", root.join("bimpipe").join("instances")),
    ]
}

/// Discovers running Revit instances from `bimplot` bridge, `bimmux` daemon, and legacy `bimpipe` daemon.
/// If both bridges run inside the same Revit PID, prefers `bimplot` (which supports `export_schedules_data` and full IFC options).
pub fn probe_targets() -> Vec<LiveTarget> {
    let mut by_pid: HashMap<u32, LiveTarget> = HashMap::new();

    for (source, dir) in instance_dirs() {
        if !dir.exists() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else { continue };
            let Ok(meta) = serde_json::from_str::<InstanceMeta>(&raw) else { continue };

            // Skip bimmux/bimpipe fallback if a higher-priority bridge is already live for this PID
            if source == "bimmux" || source == "bimpipe" {
                if let Some(existing) = by_pid.get(&meta.pid) {
                    if existing.alive {
                        continue;
                    }
                }
            }

            let started = Instant::now();
            match call_pipe(&meta.pipe_name, "ping", json!({}), 600) {
                Ok(resp) => {
                    let rtt = (started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
                    let res = resp.get("result");
                    let init = res.and_then(|r| r.get("initialized")).and_then(Value::as_bool);
                    let active_doc = res
                        .and_then(|r| r.get("active_document"))
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let capabilities = res
                        .and_then(|r| r.get("capabilities"))
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(|s| s.to_string())
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    by_pid.insert(
                        meta.pid,
                        LiveTarget {
                            meta,
                            alive: true,
                            ping_ms: Some(rtt),
                            live_initialized: init,
                            live_active_document: active_doc,
                            source_bridge: source.to_string(),
                            capabilities,
                        },
                    );
                }
                Err(_) => {
                    by_pid.entry(meta.pid).or_insert(LiveTarget {
                        meta,
                        alive: false,
                        ping_ms: None,
                        live_initialized: None,
                        live_active_document: None,
                        source_bridge: source.to_string(),
                        capabilities: Vec::new(),
                    });
                }
            }
        }
    }

    let mut out: Vec<LiveTarget> = by_pid.into_values().filter(|t| t.alive).collect();
    out.sort_by_key(|t| t.meta.pid);
    out
}

pub fn resolve_target(selector: Option<&str>) -> Result<LiveTarget, String> {
    let targets = probe_targets();
    resolve_target_from(&targets, selector)
}

fn format_ambiguous_targets(header: &str, matches: &[&LiveTarget]) -> String {
    let mut lines = vec![header.to_string()];
    for t in matches {
        let year = t.meta.revit_version.as_deref().unwrap_or("?");
        let doc = t
            .live_active_document
            .as_deref()
            .or(t.meta.active_document.as_deref())
            .filter(|s| !s.is_empty())
            .unwrap_or("(no document)");
        lines.push(format!("  pid:{}  Revit {}  {}", t.meta.pid, year, doc));
    }
    lines.push("Specify a session with --target pid:<n>.".to_string());
    lines.join("\n")
}

pub fn resolve_target_from(targets: &[LiveTarget], selector: Option<&str>) -> Result<LiveTarget, String> {
    if targets.is_empty() {
        return Err("No live Revit instance found (start Revit with bimplot or bimmux bridge installed).".to_string());
    }
    let trimmed = selector.map(str::trim).filter(|s| !s.is_empty());
    match trimmed {
        None => {
            if targets.len() == 1 {
                Ok(targets[0].clone())
            } else {
                let refs: Vec<&LiveTarget> = targets.iter().collect();
                Err(format_ambiguous_targets(
                    "Multiple live Revit sessions found:",
                    &refs,
                ))
            }
        }
        Some(sel) => {
            if let Some(pid_s) = sel.strip_prefix("pid:") {
                let pid: u32 = pid_s
                    .trim()
                    .parse()
                    .map_err(|_| format!("Invalid target PID '{}'", sel))?;
                return targets
                    .iter()
                    .find(|t| t.meta.pid == pid)
                    .cloned()
                    .ok_or_else(|| format!("Revit PID {} is not reachable.", pid));
            }
            if let Ok(pid) = sel.parse::<u32>() {
                if let Some(t) = targets.iter().find(|t| t.meta.pid == pid) {
                    return Ok(t.clone());
                }
            }
            let yr = sel.strip_prefix("revit:").unwrap_or(sel);
            let matches: Vec<&LiveTarget> = targets
                .iter()
                .filter(|t| t.meta.revit_version.as_deref() == Some(yr))
                .collect();
            match matches.len() {
                0 => Err(format!("No live Revit {} instance found.", yr)),
                1 => Ok(matches[0].clone()),
                _ => Err(format_ambiguous_targets(
                    &format!("Multiple live Revit {} sessions found:", yr),
                    &matches,
                )),
            }
        }
    }
}

/// Applies the shared long-export timeout parameters used by both `batch_export` and
/// `export_schedules_data` across CLI and GUI.
pub fn apply_long_export_timeouts(params: &mut Value) {
    if let Some(obj) = params.as_object_mut() {
        obj.insert("timeout_ms".to_string(), json!(LONG_EXPORT_TIMEOUT_MS));
        obj.insert("start_timeout_ms".to_string(), json!(EXPORT_START_TIMEOUT_MS));
    }
}

pub fn attach_export_options(
    params: &mut Value,
    on_conflict: Option<OnConflict>,
    export_id: Option<&str>,
) {
    if let Some(obj) = params.as_object_mut() {
        if let Some(mode) = on_conflict {
            obj.insert("on_conflict".to_string(), json!(mode.as_str()));
        }
        if let Some(id) = export_id.map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert("export_id".to_string(), json!(id));
        }
    }
}

pub fn call_long_export_raw(
    pipe_name: &str,
    method: &str,
    mut params: Value,
) -> Result<Value, PipeError> {
    apply_long_export_timeouts(&mut params);
    call_pipe_raw(pipe_name, method, params, EXPORT_START_TIMEOUT_MS)
}

pub fn call_long_export(
    pipe_name: &str,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    call_long_export_raw(pipe_name, method, params).map_err(|e| e.message)
}

pub fn send_cancel_export(pipe_name: &str, export_id: &str) -> Result<bool, PipeError> {
    let resp = call_pipe_raw(
        pipe_name,
        "cancel_export",
        json!({ "export_id": export_id }),
        CANCEL_CONNECT_TIMEOUT_MS,
    )?;
    Ok(resp
        .pointer("/result/cancelled")
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

fn is_failure_warning_source(source: &str) -> bool {
    let s = source.trim().to_ascii_lowercase();
    matches!(
        s.as_str(),
        "pdf_export"
            | "pdf_combine"
            | "dwg_export"
            | "image_export"
            | "img_export"
            | "ifc_export"
            | "zip_export"
    ) || s.ends_with("_export")
}

fn format_from_warning_source(source: &str) -> String {
    let s = source.trim().to_ascii_lowercase();
    if s == "pdf_combine" {
        return "pdf_combine".to_string();
    }
    if let Some(prefix) = s.strip_suffix("_export") {
        if !prefix.is_empty() {
            return prefix.to_string();
        }
    }
    if s.is_empty() {
        "export".to_string()
    } else {
        s
    }
}

pub fn extract_warnings(resp: &Value) -> (Vec<ExportFailure>, Vec<String>) {
    let mut failures = Vec::new();
    let mut notices = Vec::new();

    let warnings = resp
        .get("warnings")
        .and_then(Value::as_array)
        .or_else(|| resp.pointer("/result/warnings").and_then(Value::as_array));

    let Some(items) = warnings else {
        return (failures, notices);
    };

    for item in items {
        if let Some(obj) = item.as_object() {
            let source = obj.get("source").and_then(Value::as_str).unwrap_or("").trim();
            let message = obj.get("message").and_then(Value::as_str).unwrap_or("").trim();
            if is_failure_warning_source(source) {
                failures.push(ExportFailure {
                    format: format_from_warning_source(source),
                    message: if message.is_empty() {
                        source.to_string()
                    } else {
                        message.to_string()
                    },
                });
            } else if !message.is_empty() {
                notices.push(message.to_string());
            }
        } else if let Some(s) = item.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                notices.push(trimmed.to_string());
            }
        }
    }

    (failures, notices)
}

/// Shared normalization for `batch_export` RPC responses used by both CLI and GUI.
/// Returns `result` augmented with `failures`, `notices`, `failed_count`, and `cancelled`.
pub fn finalize_batch_export_response(resp: &Value) -> Value {
    let mut obj = resp
        .get("result")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let (failures, notices) = extract_warnings(resp);
    let dry_run = obj.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let cancelled = obj.get("cancelled").and_then(Value::as_bool).unwrap_or(false);
    let planned = obj.get("planned_count").and_then(Value::as_u64).unwrap_or(0) as usize;
    let exported = obj.get("exported_count").and_then(Value::as_u64).unwrap_or(0) as usize;
    let failed_count = if dry_run {
        0
    } else if cancelled {
        // Unreached files after cancellation are not failures.
        failures.len()
    } else {
        failures.len().max(planned.saturating_sub(exported))
    };

    obj.insert("failures".to_string(), json!(failures));
    obj.insert("notices".to_string(), json!(notices));
    obj.insert("failed_count".to_string(), json!(failed_count));
    obj.insert("cancelled".to_string(), json!(cancelled));
    Value::Object(obj)
}

pub fn cancelled_batch_export_result(out_dir: &str) -> Value {
    json!({
        "out_dir": out_dir,
        "dry_run": false,
        "planned_count": 0,
        "exported_count": 0,
        "failed_count": 0,
        "failures": [],
        "notices": [],
        "cancelled": true
    })
}

pub fn call_pipe_raw(
    pipe_name: &str,
    method: &str,
    params: Value,
    connect_timeout_ms: u64,
) -> Result<Value, PipeError> {
    let pipe_path = format!(r"\\.\pipe\{}", pipe_name);
    let deadline = Instant::now() + Duration::from_millis(connect_timeout_ms);

    let mut pipe = loop {
        match OpenOptions::new().read(true).write(true).open(&pipe_path) {
            Ok(f) => break f,
            Err(e) => {
                let is_busy = e.raw_os_error() == Some(231);
                if is_busy && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(25));
                    continue;
                }
                return Err(PipeError::transport(format!(
                    "Failed connecting to '{}': {}",
                    pipe_path, e
                )));
            }
        }
    };

    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let req = json!({
        "id": format!("bimplot-{}-{}", std::process::id(), ts_ms),
        "method": method,
        "params": params
    });
    let mut line = serde_json::to_string(&req).map_err(|e| PipeError::transport(e.to_string()))?;
    line.push('\n');

    pipe.write_all(line.as_bytes())
        .map_err(|e| PipeError::transport(format!("Failed writing RPC request: {}", e)))?;
    pipe.flush()
        .map_err(|e| PipeError::transport(format!("Failed flushing RPC request: {}", e)))?;

    let mut reader = BufReader::new(pipe);
    let mut resp_line = String::new();
    let n = reader
        .read_line(&mut resp_line)
        .map_err(|e| PipeError::transport(format!("Failed reading RPC response: {}", e)))?;
    if n == 0 {
        return Err(PipeError::transport(
            "Revit bridge closed Named Pipe without a response.",
        ));
    }

    let resp: Value = serde_json::from_str(&resp_line).map_err(|e| {
        PipeError::transport(format!("Malformed JSON response from Revit bridge: {}", e))
    })?;
    if resp.get("ok").and_then(Value::as_bool) != Some(true) {
        let code = resp
            .pointer("/error/code")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let msg = resp
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("Unknown Revit bridge error")
            .to_string();
        return Err(PipeError { code, message: msg });
    }
    Ok(resp)
}

pub fn call_pipe(
    pipe_name: &str,
    method: &str,
    params: Value,
    connect_timeout_ms: u64,
) -> Result<Value, String> {
    call_pipe_raw(pipe_name, method, params, connect_timeout_ms).map_err(|e| e.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_target(pid: u32, year: &str, doc: &str) -> LiveTarget {
        LiveTarget {
            meta: InstanceMeta {
                schema_version: Some("1".into()),
                pid,
                pipe_name: format!("bimplot-test-{}", pid),
                bridge: Some("Bimplot.RevitBridge".into()),
                daemon_version: None,
                target_framework: None,
                revit_version: Some(year.into()),
                revit_build: None,
                revit_name: None,
                started_at: None,
                initialized: Some(true),
                active_document: Some(doc.into()),
                open_documents: None,
                open_documents_count: None,
            },
            alive: true,
            ping_ms: Some(1.0),
            live_initialized: Some(true),
            live_active_document: Some(doc.into()),
            source_bridge: "bimplot".into(),
            capabilities: Vec::new(),
        }
    }

    #[test]
    fn finalize_batch_export_classifies_warnings_and_counts_failures() {
        let resp = json!({
            "ok": true,
            "result": {
                "document": "Model.rvt",
                "dry_run": false,
                "planned_count": 5,
                "exported_count": 1
            },
            "warnings": [
                { "source": "pdf_export", "message": "Sheet A-101 failed" },
                { "source": "pdf_combine", "message": "Album failed" },
                { "source": "dwg_export", "message": "DWG failed" },
                { "source": "image_export", "message": "PNG failed" },
                { "source": "img_export", "message": "JPG failed" },
                { "source": "ifc_export", "message": "IFC failed" },
                { "source": "zip_export", "message": "ZIP failed" },
                { "source": "custom_export", "message": "Custom failed" },
                { "source": "dwg_setup", "message": "Fallback setup used" }
            ]
        });

        let out = finalize_batch_export_response(&resp);
        let failures = out["failures"].as_array().unwrap();
        assert_eq!(failures.len(), 8);
        assert_eq!(failures[0], json!({ "format": "pdf", "message": "Sheet A-101 failed" }));
        assert_eq!(failures[1], json!({ "format": "pdf_combine", "message": "Album failed" }));
        assert_eq!(failures[7], json!({ "format": "custom", "message": "Custom failed" }));
        assert_eq!(out["notices"], json!(["Fallback setup used"]));
        // max(8 failures, 5 - 1 = 4) == 8
        assert_eq!(out["failed_count"], json!(8));

        // Missing files without warnings still count as failures
        let silent_miss = json!({
            "ok": true,
            "result": {
                "dry_run": false,
                "planned_count": 3,
                "exported_count": 0
            }
        });
        let out_miss = finalize_batch_export_response(&silent_miss);
        assert_eq!(out_miss["failed_count"], json!(3));
        assert_eq!(out_miss["failures"], json!([]));
        assert_eq!(out_miss["notices"], json!([]));

        // Dry run always reports failed_count == 0
        let dry = json!({
            "ok": true,
            "result": {
                "dry_run": true,
                "planned_count": 4,
                "exported_count": 0
            },
            "warnings": [
                { "source": "missing_tokens", "message": "Rev is empty" }
            ]
        });
        let out_dry = finalize_batch_export_response(&dry);
        assert_eq!(out_dry["failed_count"], json!(0));
        assert_eq!(out_dry["notices"], json!(["Rev is empty"]));
        assert_eq!(out_dry["cancelled"], json!(false));

        // Cancelled export counts only real failures, never unreached files
        let cancelled_clean = json!({
            "ok": true,
            "result": {
                "dry_run": false,
                "planned_count": 5,
                "exported_count": 2,
                "cancelled": true
            },
            "warnings": []
        });
        let out_cancel_clean = finalize_batch_export_response(&cancelled_clean);
        assert_eq!(out_cancel_clean["cancelled"], json!(true));
        assert_eq!(out_cancel_clean["failed_count"], json!(0));

        let cancelled_with_failure = json!({
            "ok": true,
            "result": {
                "dry_run": false,
                "planned_count": 5,
                "exported_count": 1,
                "cancelled": true
            },
            "warnings": [
                { "source": "pdf_export", "message": "Sheet A-101 failed" },
                { "source": "dwg_setup", "message": "Fallback setup" }
            ]
        });
        let out_cancel_fail = finalize_batch_export_response(&cancelled_with_failure);
        assert_eq!(out_cancel_fail["cancelled"], json!(true));
        assert_eq!(out_cancel_fail["failed_count"], json!(1));
        assert_eq!(out_cancel_fail["notices"], json!(["Fallback setup"]));
    }

    #[test]
    fn pipe_error_cancelled_matches_code_only_and_capability_guards_rename() {
        let by_code = PipeError {
            code: Some("CANCELLED".into()),
            message: "Removed from queue".into(),
        };
        assert!(by_code.is_cancelled());

        let by_msg_only = PipeError {
            code: Some("REVIT_API_ERROR".into()),
            message: "Export cancelled by user dialog".into(),
        };
        assert!(!by_msg_only.is_cancelled());

        let no_code = PipeError::transport("cancelled");
        assert!(!no_code.is_cancelled());

        let old_target = make_target(2001, "2026", "Model.rvt");
        assert!(ensure_on_conflict_supported(&old_target, OnConflict::Replace).is_ok());
        let err = ensure_on_conflict_supported(&old_target, OnConflict::Rename).unwrap_err();
        assert!(err.contains("Update the bimplot bridge in Revit"));

        let mut new_target = make_target(2002, "2026", "Model.rvt");
        new_target.capabilities = vec![CAP_ON_CONFLICT.into(), CAP_CANCEL_EXPORT.into()];
        assert!(ensure_on_conflict_supported(&new_target, OnConflict::Rename).is_ok());

        let mut params = json!({ "dry_run": false });
        attach_export_options(&mut params, Some(OnConflict::Rename), Some("exp-42"));
        assert_eq!(params["on_conflict"], json!("rename"));
        assert_eq!(params["export_id"], json!("exp-42"));

        assert_eq!(OnConflict::from_param(Some("rename")), OnConflict::Rename);
        assert_eq!(OnConflict::from_param(Some("replace")), OnConflict::Replace);
        assert_eq!(OnConflict::from_param(Some("unknown")), OnConflict::Replace);
        assert_eq!(OnConflict::from_param(None), OnConflict::Replace);
    }

    #[test]
    fn resolve_target_rejects_ambiguous_sessions_and_years() {
        let t1 = make_target(1001, "2026", "TowerA.rvt");
        let t2 = make_target(1002, "2026", "TowerB.rvt");
        let t3 = make_target(1003, "2024", "Annex.rvt");

        // Single session works without selector
        assert_eq!(resolve_target_from(std::slice::from_ref(&t1), None).unwrap().meta.pid, 1001);

        // Multiple sessions without selector -> error listing all
        let err = resolve_target_from(&[t1.clone(), t3.clone()], None).unwrap_err();
        assert!(err.contains("1001") && err.contains("2026") && err.contains("TowerA.rvt"));
        assert!(err.contains("1003") && err.contains("2024") && err.contains("Annex.rvt"));
        assert!(err.contains("--target pid:"));

        // Unique year works
        assert_eq!(
            resolve_target_from(&[t1.clone(), t3.clone()], Some("2024")).unwrap().meta.pid,
            1003
        );

        // Ambiguous year -> error listing matching sessions
        let err_yr = resolve_target_from(&[t1.clone(), t2.clone(), t3.clone()], Some("2026")).unwrap_err();
        assert!(err_yr.contains("1001") && err_yr.contains("TowerA.rvt"));
        assert!(err_yr.contains("1002") && err_yr.contains("TowerB.rvt"));
        assert!(!err_yr.contains("1003"));
        assert!(err_yr.contains("--target pid:"));

        // Explicit pid:<n> selects the exact session
        assert_eq!(
            resolve_target_from(&[t1, t2, t3], Some("pid:1002")).unwrap().meta.pid,
            1002
        );
    }

    #[test]
    fn long_export_timeouts_and_expected_document_shape() {
        let mut params = json!({ "ids": [1, 2] });
        apply_long_export_timeouts(&mut params);
        assert_eq!(params["timeout_ms"], json!(21_600_000));
        assert_eq!(params["start_timeout_ms"], json!(60_000));

        let expected = ExpectedDocument {
            title: "TowerA".into(),
            path: r"D:\Models\TowerA.rvt".into(),
        };
        assert_eq!(
            json!(expected),
            json!({ "title": "TowerA", "path": r"D:\Models\TowerA.rvt" })
        );
    }
}
