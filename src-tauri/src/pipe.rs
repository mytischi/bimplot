use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
                    by_pid.insert(
                        meta.pid,
                        LiveTarget {
                            meta,
                            alive: true,
                            ping_ms: Some(rtt),
                            live_initialized: init,
                            live_active_document: active_doc,
                            source_bridge: source.to_string(),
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
    if targets.is_empty() {
        return Err("No live Revit instance found (start Revit with bimplot or bimmux bridge installed).".to_string());
    }
    match selector {
        None => Ok(targets[0].clone()),
        Some(sel) => {
            let trimmed = sel.trim();
            if let Some(pid_s) = trimmed.strip_prefix("pid:") {
                let pid: u32 = pid_s.parse().map_err(|_| format!("Invalid target PID '{}'", trimmed))?;
                return targets
                    .into_iter()
                    .find(|t| t.meta.pid == pid)
                    .ok_or_else(|| format!("Revit PID {} is not reachable.", pid));
            }
            if let Ok(pid) = trimmed.parse::<u32>() {
                if let Some(t) = targets.iter().find(|t| t.meta.pid == pid) {
                    return Ok(t.clone());
                }
            }
            let yr = trimmed.strip_prefix("revit:").unwrap_or(trimmed);
            targets
                .into_iter()
                .find(|t| t.meta.revit_version.as_deref() == Some(yr))
                .ok_or_else(|| format!("No live Revit {} instance found.", yr))
        }
    }
}

pub fn call_pipe(
    pipe_name: &str,
    method: &str,
    params: Value,
    connect_timeout_ms: u64,
) -> Result<Value, String> {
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
                return Err(format!("Failed connecting to '{}': {}", pipe_path, e));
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
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');

    pipe.write_all(line.as_bytes())
        .map_err(|e| format!("Failed writing RPC request: {}", e))?;
    pipe.flush()
        .map_err(|e| format!("Failed flushing RPC request: {}", e))?;

    let mut reader = BufReader::new(pipe);
    let mut resp_line = String::new();
    let n = reader
        .read_line(&mut resp_line)
        .map_err(|e| format!("Failed reading RPC response: {}", e))?;
    if n == 0 {
        return Err("Revit bridge closed Named Pipe without a response.".to_string());
    }

    let resp: Value = serde_json::from_str(&resp_line)
        .map_err(|e| format!("Malformed JSON response from Revit bridge: {}", e))?;
    if resp.get("ok").and_then(Value::as_bool) != Some(true) {
        let msg = resp
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("Unknown Revit bridge error");
        return Err(msg.to_string());
    }
    Ok(resp)
}
