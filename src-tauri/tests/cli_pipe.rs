#![cfg(windows)]

use bimplot_lib::pipe::{OnConflict, CAP_CANCEL_EXPORT, CAP_ON_CONFLICT};
use bimplot_lib::presets::ExportPreset;
use bimplot_lib::schedules::{default_zip_path, ScheduleCatalogItem};
use bimplot_lib::{
    cancel_export_sync, check_export_conflicts_sync, run_batch_export_sync, ExportRegistry,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

type Handle = *mut std::ffi::c_void;
const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
const PIPE_WAIT: u32 = 0x0000_0000;
const PIPE_UNLIMITED_INSTANCES: u32 = 255;
const ERROR_PIPE_CONNECTED: u32 = 535;

#[link(name = "kernel32")]
extern "system" {
    fn CreateNamedPipeW(
        lp_name: *const u16,
        dw_open_mode: u32,
        dw_pipe_mode: u32,
        n_max_instances: u32,
        n_out_buffer_size: u32,
        n_in_buffer_size: u32,
        n_default_time_out: u32,
        lp_security_attributes: *mut std::ffi::c_void,
    ) -> Handle;
    fn ConnectNamedPipe(h_named_pipe: Handle, lp_overlapped: *mut std::ffi::c_void) -> i32;
    fn FlushFileBuffers(h_file: Handle) -> i32;
    fn DisconnectNamedPipe(h_named_pipe: Handle) -> i32;
    fn CloseHandle(h_object: Handle) -> i32;
    fn GetLastError() -> u32;
}

static TEST_SEQ: AtomicUsize = AtomicUsize::new(1);

fn next_id() -> usize {
    TEST_SEQ.fetch_add(1, Ordering::Relaxed)
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

struct TempSandbox {
    root: PathBuf,
    local_app_data: PathBuf,
    app_data: PathBuf,
    work_dir: PathBuf,
}

impl TempSandbox {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "bimplot_it_{}_{}_{}",
            label,
            std::process::id(),
            next_id()
        ));
        let local_app_data = root.join("local");
        let app_data = root.join("roaming");
        let work_dir = root.join("work");
        fs::create_dir_all(local_app_data.join("bimplot").join("instances")).unwrap();
        fs::create_dir_all(&app_data).unwrap();
        fs::create_dir_all(&work_dir).unwrap();
        Self {
            root,
            local_app_data,
            app_data,
            work_dir,
        }
    }

    fn register_instance(&self, pid: u32, revit_version: &str, pipe_name: &str, active_doc: &str) {
        let inst_path = self
            .local_app_data
            .join("bimplot")
            .join("instances")
            .join(format!("revit_{}.json", pid));
        let meta = json!({
            "schema_version": "1",
            "pid": pid,
            "pipe_name": pipe_name,
            "bridge": "Bimplot.RevitBridge",
            "revit_version": revit_version,
            "initialized": true,
            "active_document": active_doc
        });
        fs::write(inst_path, serde_json::to_string_pretty(&meta).unwrap()).unwrap();
    }

    fn write_preset(&self, filename: &str, content: &str) -> PathBuf {
        let p = self.root.join(filename);
        fs::write(&p, content).unwrap();
        p
    }

    fn run_cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_bimplot-cli"))
            .args(args)
            .current_dir(&self.work_dir)
            .env("LOCALAPPDATA", &self.local_app_data)
            .env("APPDATA", &self.app_data)
            .output()
            .expect("failed running bimplot-cli")
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

type PipeHandler = Arc<dyn Fn(&str, &Value) -> Value + Send + Sync>;

struct FakePipeServer {
    pipe_name: String,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<Value>>>,
    handle: Option<JoinHandle<()>>,
}

impl FakePipeServer {
    fn start(label: &str, handler: PipeHandler) -> Self {
        let pipe_name = format!(
            "bimplot-test-{}-{}-{}",
            label,
            std::process::id(),
            next_id()
        );
        let full_path = format!(r"\\.\pipe\{}", pipe_name);
        let wide_path = to_wide_null(&full_path);
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));

        let stop_bg = Arc::clone(&stop);
        let reqs_bg = Arc::clone(&requests);
        let (ready_tx, ready_rx) = mpsc::channel::<()>();

        let handle = thread::spawn(move || {
            let mut signaled = false;
            while !stop_bg.load(Ordering::SeqCst) {
                let raw = unsafe {
                    CreateNamedPipeW(
                        wide_path.as_ptr(),
                        PIPE_ACCESS_DUPLEX,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                        PIPE_UNLIMITED_INSTANCES,
                        65536,
                        65536,
                        0,
                        std::ptr::null_mut(),
                    )
                };
                if raw == INVALID_HANDLE_VALUE {
                    break;
                }
                if !signaled {
                    let _ = ready_tx.send(());
                    signaled = true;
                }

                let connected = unsafe {
                    let ok = ConnectNamedPipe(raw, std::ptr::null_mut());
                    ok != 0 || GetLastError() == ERROR_PIPE_CONNECTED
                };
                if !connected {
                    unsafe {
                        CloseHandle(raw);
                    }
                    continue;
                }
                if stop_bg.load(Ordering::SeqCst) {
                    unsafe {
                        DisconnectNamedPipe(raw);
                        CloseHandle(raw);
                    }
                    break;
                }

                // Handle each connected client on its own thread so concurrent RPCs
                // (e.g. cancel_export during a running batch_export) never block accept.
                let handler_cl = Arc::clone(&handler);
                let reqs_cl = Arc::clone(&reqs_bg);
                let raw_addr = raw as usize;
                thread::spawn(move || {
                    let raw_handle = raw_addr as Handle;
                    let mut file = unsafe { File::from_raw_handle(raw_handle as RawHandle) };
                    let mut line = String::new();
                    let read_ok = {
                        let mut reader = BufReader::new(&file);
                        reader.read_line(&mut line).unwrap_or(0) > 0
                    };
                    if read_ok {
                        if let Ok(req) = serde_json::from_str::<Value>(&line) {
                            reqs_cl.lock().unwrap().push(req.clone());
                            let id = req.get("id").and_then(Value::as_str).unwrap_or("0");
                            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                            let params =
                                req.get("params").cloned().unwrap_or_else(|| json!({}));
                            let mut resp = handler_cl(method, &params);
                            if let Some(obj) = resp.as_object_mut() {
                                obj.entry("id".to_string()).or_insert_with(|| json!(id));
                            }
                            let mut resp_str = serde_json::to_string(&resp).unwrap();
                            resp_str.push('\n');
                            let _ = file.write_all(resp_str.as_bytes());
                            let _ = file.flush();
                        }
                    }
                    unsafe {
                        FlushFileBuffers(raw_handle);
                        DisconnectNamedPipe(raw_handle);
                    }
                    drop(file);
                });
            }
        });

        ready_rx.recv().expect("fake pipe server failed to start");

        Self {
            pipe_name,
            stop,
            requests,
            handle: Some(handle),
        }
    }

    fn captured_requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for FakePipeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let full_path = format!(r"\\.\pipe\{}", self.pipe_name);
        let _ = OpenOptions::new().read(true).write(true).open(&full_path);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn ok_ping(doc: &str) -> Value {
    json!({
        "ok": true,
        "result": {
            "initialized": true,
            "active_document": doc
        },
        "warnings": []
    })
}

fn ok_ping_with_caps(doc: &str, caps: &[&str]) -> Value {
    json!({
        "ok": true,
        "result": {
            "initialized": true,
            "active_document": doc,
            "capabilities": caps
        },
        "warnings": []
    })
}

static PROCESS_ENV_LOCK: Mutex<()> = Mutex::new(());

/// Serializes in-process tests that temporarily redirect LOCALAPPDATA / APPDATA to a sandbox.
struct ScopedSandboxEnv {
    _lock: std::sync::MutexGuard<'static, ()>,
    prev_local: Option<String>,
    prev_roaming: Option<String>,
}

impl ScopedSandboxEnv {
    fn enter(sb: &TempSandbox) -> Self {
        let lock = PROCESS_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_local = std::env::var("LOCALAPPDATA").ok();
        let prev_roaming = std::env::var("APPDATA").ok();
        std::env::set_var("LOCALAPPDATA", &sb.local_app_data);
        std::env::set_var("APPDATA", &sb.app_data);
        Self {
            _lock: lock,
            prev_local,
            prev_roaming,
        }
    }
}

impl Drop for ScopedSandboxEnv {
    fn drop(&mut self) {
        if let Some(ref v) = self.prev_local {
            std::env::set_var("LOCALAPPDATA", v);
        } else {
            std::env::remove_var("LOCALAPPDATA");
        }
        if let Some(ref v) = self.prev_roaming {
            std::env::set_var("APPDATA", v);
        } else {
            std::env::remove_var("APPDATA");
        }
    }
}

#[test]
fn partial_failure_text_mode_exits_1_prints_messages_resolves_out_and_sends_timeouts() {
    let sb = TempSandbox::new("partial_txt");
    let server = FakePipeServer::start(
        "partial_txt",
        Arc::new(|method, params| match method {
            "ping" => ok_ping("SampleModel.rvt"),
            "batch_export" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "out_dir": params["out_dir"].as_str().unwrap_or(""),
                    "dry_run": false,
                    "selected_count": 3,
                    "planned_count": 3,
                    "exported_count": 1
                },
                "warnings": [
                    { "source": "pdf_export", "message": "Sheet A-102 failed to print" },
                    { "source": "dwg_setup", "message": "Setup not found, using default" }
                ]
            }),
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(51001, "2026", &server.pipe_name, "SampleModel.rvt");

    let preset_path = sb.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf, ifc]\n",
    );

    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/rel",
    ]);

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(1),
        "expected exit 1 on partial failure; stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("Sheet A-102 failed to print"),
        "expected failure message on stderr, got: {stderr}"
    );
    assert!(
        stderr.contains("Setup not found, using default"),
        "expected notice message on stderr, got: {stderr}"
    );

    let reqs = server.captured_requests();
    let export_req = reqs
        .iter()
        .find(|r| r["method"] == "batch_export")
        .expect("batch_export request not recorded");
    let params = &export_req["params"];
    assert_eq!(params["timeout_ms"], json!(21_600_000));
    assert_eq!(params["start_timeout_ms"], json!(60_000));
    assert!(
        params["formats"]["ifc"].get("store_ifc_guid").is_none(),
        "store_ifc_guid must not be sent"
    );

    let sent_out = Path::new(params["out_dir"].as_str().unwrap());
    assert!(
        sent_out.is_absolute(),
        "expected absolute out_dir, got: {}",
        sent_out.display()
    );
    assert_eq!(sent_out, sb.work_dir.join("OUT").join("rel"));
}

#[test]
fn partial_failure_json_mode_emits_single_document_with_ok_false() {
    let sb = TempSandbox::new("partial_json");
    let server = FakePipeServer::start(
        "partial_json",
        Arc::new(|method, params| match method {
            "ping" => ok_ping("SampleModel.rvt"),
            "batch_export" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "out_dir": params["out_dir"].as_str().unwrap_or(""),
                    "dry_run": false,
                    "selected_count": 3,
                    "planned_count": 3,
                    "exported_count": 1
                },
                "warnings": [
                    { "source": "pdf_export", "message": "Sheet A-102 failed to print" },
                    { "source": "dwg_setup", "message": "Setup not found, using default" }
                ]
            }),
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(51002, "2026", &server.pipe_name, "SampleModel.rvt");

    let preset_path = sb.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );

    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/json",
        "--json",
    ]);

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(1),
        "expected exit 1 on partial failure; stdout={stdout} stderr={stderr}"
    );
    let trimmed = stdout.trim();
    let doc: Value = serde_json::from_str(trimmed)
        .unwrap_or_else(|e| panic!("stdout must be a single valid JSON document ({e}): {stdout}"));
    assert_eq!(doc["ok"], json!(false));
    assert_eq!(doc["failed_count"], json!(2));
    assert_eq!(doc["planned_count"], json!(3));
    assert_eq!(doc["exported_count"], json!(1));
    assert_eq!(
        doc["failures"],
        json!([{ "format": "pdf", "message": "Sheet A-102 failed to print" }])
    );
    assert_eq!(doc["notices"], json!(["Setup not found, using default"]));
}

#[test]
fn dry_run_plan_reports_zero_failures_and_exits_0() {
    let sb = TempSandbox::new("dry_run");
    let server = FakePipeServer::start(
        "dry_run",
        Arc::new(|method, params| match method {
            "ping" => ok_ping("SampleModel.rvt"),
            "batch_export" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "out_dir": params["out_dir"].as_str().unwrap_or(""),
                    "dry_run": true,
                    "selected_count": 3,
                    "planned_count": 3,
                    "exported_count": 0
                },
                "warnings": []
            }),
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(51003, "2026", &server.pipe_name, "SampleModel.rvt");

    let preset_path = sb.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );

    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/plan",
        "--plan",
        "--json",
    ]);

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stdout={stdout}");
    let doc: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(doc["ok"], json!(true));
    assert_eq!(doc["failed_count"], json!(0));
    assert_eq!(doc["planned_count"], json!(3));
}

#[test]
fn unmatched_ids_is_an_error() {
    let sb = TempSandbox::new("unmatched_ids");
    let server = FakePipeServer::start(
        "unmatched_ids",
        Arc::new(|method, params| match method {
            "ping" => ok_ping("SampleModel.rvt"),
            "batch_export" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "out_dir": params["out_dir"].as_str().unwrap_or(""),
                    "dry_run": false,
                    "selected_count": 0,
                    "planned_count": 0,
                    "exported_count": 0
                },
                "warnings": []
            }),
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(51004, "2026", &server.pipe_name, "SampleModel.rvt");

    let preset_path = sb.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );

    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--ids",
        "999999",
        "--out",
        "OUT/ids",
        "--json",
    ]);

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "expected exit 1, stdout={stdout}");
    let doc: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(doc["ok"], json!(false));
    assert!(doc["error"].as_str().is_some());
}

#[test]
fn two_sessions_without_target_or_with_ambiguous_year_fail_with_listing() {
    let sb = TempSandbox::new("two_sessions");
    let s1 = FakePipeServer::start(
        "two_a",
        Arc::new(|method, _| match method {
            "ping" => ok_ping("ModelAlpha.rvt"),
            "export_catalog" => json!({
                "ok": true,
                "result": { "document": "ModelAlpha.rvt", "sheets_count": 1, "views": [], "schedules_count": 0 },
                "warnings": []
            }),
            _ => json!({ "ok": false, "error": { "message": "unexpected" } }),
        }),
    );
    let s2 = FakePipeServer::start(
        "two_b",
        Arc::new(|method, _| match method {
            "ping" => ok_ping("ModelBeta.rvt"),
            "export_catalog" => json!({
                "ok": true,
                "result": { "document": "ModelBeta.rvt", "sheets_count": 2, "views": [], "schedules_count": 0 },
                "warnings": []
            }),
            _ => json!({ "ok": false, "error": { "message": "unexpected" } }),
        }),
    );
    sb.register_instance(52001, "2026", &s1.pipe_name, "ModelAlpha.rvt");
    sb.register_instance(52002, "2026", &s2.pipe_name, "ModelBeta.rvt");

    // 1. No --target
    let out_none = sb.run_cli(&["list"]);
    let err_none = String::from_utf8_lossy(&out_none.stderr);
    assert_eq!(out_none.status.code(), Some(1), "expected exit 1, stderr={err_none}");
    assert!(err_none.contains("52001"), "stderr={err_none}");
    assert!(err_none.contains("52002"), "stderr={err_none}");
    assert!(err_none.contains("2026"), "stderr={err_none}");
    assert!(err_none.contains("ModelAlpha.rvt"), "stderr={err_none}");
    assert!(err_none.contains("ModelBeta.rvt"), "stderr={err_none}");
    assert!(err_none.contains("--target pid:"), "stderr={err_none}");

    // 2. Ambiguous year
    let out_yr = sb.run_cli(&["list", "--target", "2026"]);
    let err_yr = String::from_utf8_lossy(&out_yr.stderr);
    assert_eq!(out_yr.status.code(), Some(1), "expected exit 1, stderr={err_yr}");
    assert!(err_yr.contains("52001"), "stderr={err_yr}");
    assert!(err_yr.contains("52002"), "stderr={err_yr}");
    assert!(err_yr.contains("--target pid:"), "stderr={err_yr}");

    // 3. Explicit --target pid:52002 succeeds
    let out_pid = sb.run_cli(&["list", "--target", "pid:52002", "--json"]);
    let stdout_pid = String::from_utf8_lossy(&out_pid.stdout);
    assert_eq!(out_pid.status.code(), Some(0), "stdout={stdout_pid}");
    let cat: Value = serde_json::from_str(stdout_pid.trim()).unwrap();
    assert_eq!(cat["document"], json!("ModelBeta.rvt"));
}

#[test]
fn schedules_export_sends_timeouts_and_deduplicates_filenames() {
    let sb = TempSandbox::new("sched_cli");
    let server = FakePipeServer::start(
        "sched_cli",
        Arc::new(|method, _| match method {
            "ping" => ok_ping("SampleModel.rvt"),
            "export_schedules_data" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "schedules": [
                        {
                            "id": 20,
                            "name": "Doors 1:2",
                            "title": "Second by ID",
                            "headers": ["Mark"],
                            "rows": [["D-20"]],
                            "totals": []
                        },
                        {
                            "id": 10,
                            "name": "Doors 1/2",
                            "title": "First by ID",
                            "headers": ["Mark"],
                            "rows": [["D-10"]],
                            "totals": []
                        }
                    ]
                },
                "warnings": []
            }),
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(53001, "2026", &server.pipe_name, "SampleModel.rvt");

    let preset_path = sb.write_preset(
        "sched.yaml",
        "schema: export-preset.v1\nid: sched\nname: Sched\nscope: schedules\nschedule_formats: [csv]\nfolder_by_format: false\n",
    );

    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/sched",
        "--json",
    ]);

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stdout={stdout}");
    let doc: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(doc["ok"], json!(true));
    assert_eq!(doc["exported_count"], json!(2));
    assert_eq!(doc["failed_count"], json!(0));

    let reqs = server.captured_requests();
    let sched_req = reqs
        .iter()
        .find(|r| r["method"] == "export_schedules_data")
        .expect("export_schedules_data request not recorded");
    assert_eq!(sched_req["params"]["timeout_ms"], json!(21_600_000));
    assert_eq!(sched_req["params"]["start_timeout_ms"], json!(60_000));

    let out_dir = sb.work_dir.join("OUT").join("sched");
    let first = fs::read_to_string(out_dir.join("Doors_1_2.csv")).unwrap();
    let second = fs::read_to_string(out_dir.join("Doors_1_2_2.csv")).unwrap();
    assert!(first.contains("D-10"), "ascending id 10 must get base stem: {first}");
    assert!(second.contains("D-20"), "ascending id 20 must get _2 stem: {second}");
}

#[test]
fn rename_with_old_bridge_is_refused_before_any_export_request() {
    let sb = TempSandbox::new("old_bridge_rename");
    let server = FakePipeServer::start(
        "old_bridge_rename",
        Arc::new(|method, _| match method {
            // Old bridge: no capabilities field
            "ping" => ok_ping("SampleModel.rvt"),
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(54001, "2026", &server.pipe_name, "SampleModel.rvt");

    let preset_path = sb.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );

    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/rename_refused",
        "--on-conflict",
        "rename",
        "--json",
    ]);

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "stdout={stdout}");
    let doc: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(doc["ok"], json!(false));
    let err_msg = doc["error"].as_str().unwrap_or("");
    assert!(
        err_msg.contains("Update the bimplot bridge in Revit"),
        "expected update message, got: {err_msg}"
    );

    // Must never send batch_export to an old bridge in rename mode
    let reqs = server.captured_requests();
    assert!(
        reqs.iter().all(|r| r["method"] == "ping"),
        "expected only ping requests, got: {:?}",
        reqs
    );
}

#[test]
fn export_passes_on_conflict_and_export_id_and_cli_rejects_unknown_mode() {
    let sb = TempSandbox::new("pass_params");
    let server = FakePipeServer::start(
        "pass_params",
        Arc::new(|method, params| match method {
            "ping" => ok_ping_with_caps("SampleModel.rvt", &[CAP_ON_CONFLICT, CAP_CANCEL_EXPORT]),
            "batch_export" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "out_dir": params["out_dir"].as_str().unwrap_or(""),
                    "dry_run": false,
                    "selected_count": 1,
                    "planned_count": 1,
                    "exported_count": 1,
                    "cancelled": false
                },
                "warnings": []
            }),
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(54002, "2026", &server.pipe_name, "SampleModel.rvt");

    let preset_path = sb.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );

    // Invalid --on-conflict value rejected by clap before connecting
    let bad = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/bad",
        "--on-conflict",
        "skip",
    ]);
    assert_ne!(bad.status.code(), Some(0));

    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/ok_rename",
        "--on-conflict",
        "rename",
        "--json",
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stdout={stdout}");
    let doc: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(doc["ok"], json!(true));
    assert_eq!(doc["cancelled"], json!(false));

    let reqs = server.captured_requests();
    let exp = reqs
        .iter()
        .find(|r| r["method"] == "batch_export")
        .expect("batch_export not sent");
    assert_eq!(exp["params"]["on_conflict"], json!("rename"));
    assert!(
        exp["params"]["export_id"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false),
        "export_id must be passed: {:?}",
        exp["params"]
    );
}

#[test]
fn cancelled_export_counts_real_failures_only_and_matches_error_code_not_text() {
    // 1. Running export cancelled partway with 1 real failure out of 5 planned (2 exported)
    let sb1 = TempSandbox::new("cancel_running_partial");
    let s1 = FakePipeServer::start(
        "cancel_running_partial",
        Arc::new(|method, params| match method {
            "ping" => ok_ping_with_caps("SampleModel.rvt", &[CAP_ON_CONFLICT, CAP_CANCEL_EXPORT]),
            "batch_export" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "out_dir": params["out_dir"].as_str().unwrap_or(""),
                    "dry_run": false,
                    "selected_count": 5,
                    "planned_count": 5,
                    "exported_count": 2,
                    "cancelled": true
                },
                "warnings": [
                    { "source": "pdf_export", "message": "Sheet A-102 failed" }
                ]
            }),
            _ => json!({ "ok": false, "error": { "message": "unexpected" } }),
        }),
    );
    sb1.register_instance(54003, "2026", &s1.pipe_name, "SampleModel.rvt");
    let p1 = sb1.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );
    let o1 = sb1.run_cli(&[
        "export",
        "--profile",
        p1.to_str().unwrap(),
        "--out",
        "OUT/c1",
        "--json",
    ]);
    assert_eq!(o1.status.code(), Some(1));
    let d1: Value = serde_json::from_str(String::from_utf8_lossy(&o1.stdout).trim()).unwrap();
    assert_eq!(d1["cancelled"], json!(true));
    assert_eq!(d1["failed_count"], json!(1), "must count only real failure, not unreached files: {d1}");
    assert_eq!(d1["ok"], json!(false));

    // 2. Queued export cancelled via error code CANCELLED -> normal cancelled result, exit 0
    let sb2 = TempSandbox::new("cancel_queued");
    let s2 = FakePipeServer::start(
        "cancel_queued",
        Arc::new(|method, _| match method {
            "ping" => ok_ping_with_caps("SampleModel.rvt", &[CAP_ON_CONFLICT, CAP_CANCEL_EXPORT]),
            "batch_export" => json!({
                "ok": false,
                "error": {
                    "code": "CANCELLED",
                    "message": "Export removed from queue"
                }
            }),
            _ => json!({ "ok": false, "error": { "message": "unexpected" } }),
        }),
    );
    sb2.register_instance(54004, "2026", &s2.pipe_name, "SampleModel.rvt");
    let p2 = sb2.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );
    let o2 = sb2.run_cli(&[
        "export",
        "--profile",
        p2.to_str().unwrap(),
        "--out",
        "OUT/c2",
        "--json",
    ]);
    assert_eq!(o2.status.code(), Some(0));
    let d2: Value = serde_json::from_str(String::from_utf8_lossy(&o2.stdout).trim()).unwrap();
    assert_eq!(d2["ok"], json!(true));
    assert_eq!(d2["cancelled"], json!(true));
    assert_eq!(d2["exported_count"], json!(0));
    assert_eq!(d2["failed_count"], json!(0));
    assert_eq!(d2["failures"], json!([]));

    // 3. Error whose message mentions "cancelled" but code is NOT CANCELLED -> remains an error
    let sb3 = TempSandbox::new("cancel_wrong_code");
    let s3 = FakePipeServer::start(
        "cancel_wrong_code",
        Arc::new(|method, _| match method {
            "ping" => ok_ping_with_caps("SampleModel.rvt", &[CAP_ON_CONFLICT, CAP_CANCEL_EXPORT]),
            "batch_export" => json!({
                "ok": false,
                "error": {
                    "code": "REVIT_API_ERROR",
                    "message": "Operation cancelled inside Revit dialog"
                }
            }),
            _ => json!({ "ok": false, "error": { "message": "unexpected" } }),
        }),
    );
    sb3.register_instance(54005, "2026", &s3.pipe_name, "SampleModel.rvt");
    let p3 = sb3.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );
    let o3 = sb3.run_cli(&[
        "export",
        "--profile",
        p3.to_str().unwrap(),
        "--out",
        "OUT/c3",
        "--json",
    ]);
    assert_eq!(o3.status.code(), Some(1));
    let d3: Value = serde_json::from_str(String::from_utf8_lossy(&o3.stdout).trim()).unwrap();
    assert_eq!(d3["ok"], json!(false));
    assert!(d3["error"].as_str().unwrap_or("").contains("cancelled"));
}

#[test]
fn cli_text_mode_prints_one_notice_for_replaced_files_and_plan_writes_nothing() {
    let sb = TempSandbox::new("cli_replace_notice");
    let out_dir = sb.work_dir.join("OUT").join("replace_txt");
    let pdf_dir = out_dir.join("PDF");
    fs::create_dir_all(&pdf_dir).unwrap();
    let f1 = pdf_dir.join("A-101.pdf");
    let f2 = pdf_dir.join("A-102.pdf");
    fs::write(&f1, b"old1").unwrap();
    fs::write(&f2, b"old2").unwrap();

    let f1_str = f1.to_string_lossy().to_string();
    let f2_str = f2.to_string_lossy().to_string();
    let server = FakePipeServer::start(
        "cli_replace_notice",
        Arc::new(move |method, params| match method {
            "ping" => ok_ping_with_caps("SampleModel.rvt", &[CAP_ON_CONFLICT, CAP_CANCEL_EXPORT]),
            "batch_export" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "out_dir": params["out_dir"].as_str().unwrap_or(""),
                    "dry_run": params["dry_run"].as_bool().unwrap_or(false),
                    "selected_count": 2,
                    "planned_count": 2,
                    "exported_count": 2,
                    "exported": [
                        { "format": "pdf", "path": f1_str },
                        { "format": "pdf", "path": f2_str }
                    ],
                    "cancelled": false
                },
                "warnings": []
            }),
            "export_catalog" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "schedules": [
                        { "id": 10, "name": "Doors" }
                    ]
                },
                "warnings": []
            }),
            _ => json!({ "ok": false, "error": { "message": "unexpected" } }),
        }),
    );
    sb.register_instance(54006, "2026", &server.pipe_name, "SampleModel.rvt");

    let pd_preset = sb.write_preset(
        "pd.yaml",
        "schema: export-preset.v1\nid: pd\nname: PD\nscope: sheets\nformats: [pdf]\n",
    );
    let out = sb.run_cli(&[
        "export",
        "--profile",
        pd_preset.to_str().unwrap(),
        "--out",
        "OUT/replace_txt",
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stderr={stderr}");
    assert!(
        stderr.contains("notice: Replaced 2 existing files."),
        "expected replace notice on stderr, got: {stderr}"
    );

    // Schedules --plan must write nothing and not create output directory
    let sched_preset = sb.write_preset(
        "sched.yaml",
        "schema: export-preset.v1\nid: sched\nname: Sched\nscope: schedules\nschedule_formats: [csv]\n",
    );
    let plan_dir = sb.work_dir.join("OUT").join("plan_no_write");
    let plan_out = sb.run_cli(&[
        "export",
        "--profile",
        sched_preset.to_str().unwrap(),
        "--out",
        "OUT/plan_no_write",
        "--plan",
        "--json",
    ]);
    assert_eq!(plan_out.status.code(), Some(0));
    assert!(!plan_dir.exists(), "--plan must not create output dir");
    let plan_doc: Value =
        serde_json::from_str(String::from_utf8_lossy(&plan_out.stdout).trim()).unwrap();
    assert_eq!(plan_doc["ok"], json!(true));
    assert_eq!(plan_doc["dry_run"], json!(true));
    assert_eq!(plan_doc["planned_count"], json!(1));
    assert_eq!(plan_doc["cancelled"], json!(false));
}

#[test]
fn schedule_rename_keeps_old_file_bytes_intact_and_conflict_check_matches_written_files() {
    let sb = TempSandbox::new("sched_rename_it");
    let server = FakePipeServer::start(
        "sched_rename_it",
        Arc::new(|method, _| match method {
            // Even an old bridge without capabilities must support schedule rename (handled in Rust)
            "ping" => ok_ping("SampleModel.rvt"),
            "export_schedules_data" => json!({
                "ok": true,
                "result": {
                    "document": "SampleModel.rvt",
                    "schedules": [
                        {
                            "id": 10,
                            "name": "Doors",
                            "title": "Doors",
                            "headers": ["Mark"],
                            "rows": [["D-NEW"]],
                            "totals": []
                        }
                    ]
                },
                "warnings": []
            }),
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(54007, "2026", &server.pipe_name, "SampleModel.rvt");

    let out_dir = sb.work_dir.join("OUT").join("sched_ren");
    fs::create_dir_all(out_dir.join("XLSX")).unwrap();
    fs::create_dir_all(out_dir.join("CSV")).unwrap();

    let old_xlsx = out_dir.join("XLSX").join("schedules.xlsx");
    let old_csv = out_dir.join("CSV").join("Doors.csv");
    let old_zip = default_zip_path(&out_dir);
    let xlsx_bytes = b"ORIGINAL_XLSX_SENTINEL";
    let csv_bytes = b"ORIGINAL_CSV_SENTINEL";
    let zip_bytes = b"ORIGINAL_ZIP_SENTINEL";
    fs::write(&old_xlsx, xlsx_bytes).unwrap();
    fs::write(&old_csv, csv_bytes).unwrap();
    fs::write(&old_zip, zip_bytes).unwrap();

    let preset = ExportPreset {
        scope: "schedules".into(),
        schedule_formats: vec!["xlsx".into(), "csv".into()],
        folder_by_format: true,
        zip: true,
        ..Default::default()
    };
    let items = vec![ScheduleCatalogItem {
        id: 10,
        name: "Doors".into(),
    }];

    // Conflict check for schedules must match the exact pre-existing files without any Revit RPC
    let reg = Arc::new(ExportRegistry::new());
    let check = check_export_conflicts_sync(
        reg.register(Some("chk-sched")),
        None,
        &preset,
        &out_dir.to_string_lossy(),
        &[10],
        None,
        Some("chk-sched"),
        Some(&items),
    )
    .unwrap();
    assert!(check.can_rename);
    assert!(!check.cancelled);
    assert_eq!(check.planned_count, 2);
    let check_set: HashSet<String> = check
        .existing
        .iter()
        .map(|s| s.replace('/', "\\").to_lowercase())
        .collect();
    let expected_set: HashSet<String> = [
        old_xlsx.to_string_lossy().to_string(),
        old_csv.to_string_lossy().to_string(),
        old_zip.to_string_lossy().to_string(),
    ]
    .into_iter()
    .map(|s| s.replace('/', "\\").to_lowercase())
    .collect();
    assert_eq!(check_set, expected_set);
    assert!(
        server.captured_requests().is_empty(),
        "schedule conflict check must not call Revit"
    );

    // Run CLI schedule export in rename mode
    let preset_path = sb.write_preset(
        "sched_ren.yaml",
        "schema: export-preset.v1\nid: sched-ren\nname: SchedRen\nscope: schedules\nschedule_formats: [xlsx, csv]\nfolder_by_format: true\nzip: true\n",
    );
    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/sched_ren",
        "--on-conflict",
        "rename",
        "--json",
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stdout={stdout}");
    let doc: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(doc["ok"], json!(true));
    assert_eq!(doc["cancelled"], json!(false));
    assert_eq!(doc["exported_count"], json!(2));

    // Old files must keep their exact original bytes
    assert_eq!(fs::read(&old_xlsx).unwrap(), xlsx_bytes);
    assert_eq!(fs::read(&old_csv).unwrap(), csv_bytes);
    assert_eq!(fs::read(&old_zip).unwrap(), zip_bytes);

    // New files written with _2 suffixes inside out_dir
    assert!(out_dir.join("XLSX").join("schedules_2.xlsx").exists());
    let new_csv = fs::read_to_string(out_dir.join("CSV").join("Doors_2.csv")).unwrap();
    assert!(new_csv.contains("D-NEW"));
    let new_zip = out_dir.join("sched_ren_2.zip");
    assert!(new_zip.exists());

    // One notice mentioning 3 renamed files (xlsx + csv + zip)
    let notices = doc["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].as_str().unwrap().contains("3"));
}

#[test]
fn cancelling_during_running_batch_export_does_not_deadlock() {
    let sb = TempSandbox::new("cancel_live");
    let (started_tx, started_rx) = mpsc::channel::<String>();
    let (cancel_tx, cancel_rx) = mpsc::channel::<String>();
    let started_tx = Arc::new(Mutex::new(Some(started_tx)));
    let cancel_tx = Arc::new(Mutex::new(Some(cancel_tx)));
    let cancel_rx = Arc::new(Mutex::new(cancel_rx));
    let overtaken = AtomicBool::new(false);

    let server = FakePipeServer::start(
        "cancel_live",
        Arc::new(move |method, params| match method {
            "ping" => ok_ping_with_caps("SampleModel.rvt", &[CAP_ON_CONFLICT, CAP_CANCEL_EXPORT]),
            "batch_export" => {
                let eid = params["export_id"].as_str().unwrap_or("").to_string();
                if let Some(tx) = started_tx.lock().unwrap().take() {
                    let _ = tx.send(eid.clone());
                }
                let got = cancel_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10));
                let was_cancelled = matches!(got, Ok(ref cid) if cid == &eid);
                json!({
                    "ok": true,
                    "result": {
                        "document": "SampleModel.rvt",
                        "out_dir": params["out_dir"].as_str().unwrap_or(""),
                        "dry_run": false,
                        "selected_count": 4,
                        "planned_count": 4,
                        "exported_count": 1,
                        "cancelled": was_cancelled
                    },
                    "warnings": []
                })
            }
            "cancel_export" => {
                // The first cancel overtakes the export: the bridge does not know the id yet.
                if !overtaken.swap(true, Ordering::SeqCst) {
                    return json!({ "ok": true, "result": { "cancelled": false }, "warnings": [] });
                }
                let cid = params["export_id"].as_str().unwrap_or("").to_string();
                if let Some(tx) = cancel_tx.lock().unwrap().take() {
                    let _ = tx.send(cid);
                }
                json!({
                    "ok": true,
                    "result": { "cancelled": true },
                    "warnings": []
                })
            }
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(54008, "2026", &server.pipe_name, "SampleModel.rvt");
    let _env = ScopedSandboxEnv::enter(&sb);

    let registry = Arc::new(ExportRegistry::new());
    let export_id = "exp-live-cancel-1";
    let guard = registry.register(Some(export_id));
    let out_dir = sb.work_dir.join("OUT").join("live_cancel");
    let out_dir_str = out_dir.to_string_lossy().to_string();
    let preset = ExportPreset::default();

    let worker = thread::spawn(move || {
        run_batch_export_sync(
            guard,
            Some("pid:54008"),
            &preset,
            &out_dir_str,
            &[101, 102, 103, 104],
            None,
            OnConflict::Replace,
            Some(export_id),
        )
    });

    // Wait until batch_export is actively running inside the fake bridge
    let running_id = started_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("batch_export did not start in time");
    assert_eq!(running_id, export_id);

    // Send cancel_export on a separate connection while batch_export is still blocked
    let cancel_res = cancel_export_sync(&registry, Some("pid:54008"), export_id).unwrap();
    assert!(cancel_res, "expected cancel_export to return true");

    let export_res = worker.join().expect("export thread panicked").unwrap();
    assert_eq!(export_res["cancelled"], json!(true));
    assert_eq!(export_res["exported_count"], json!(1));
    assert_eq!(export_res["failed_count"], json!(0));
    assert_eq!(
        registry.active_count(),
        0,
        "registry must be cleaned up on exit"
    );
}

#[test]
fn check_export_conflicts_sheets_skips_empty_dir_checks_existing_and_handles_cancel() {
    let sb = TempSandbox::new("check_conflicts_sheets");
    let existing_dir = sb.work_dir.join("OUT").join("populated");
    fs::create_dir_all(existing_dir.join("PDF")).unwrap();
    let existing_pdf = existing_dir.join("PDF").join("A-101.pdf");
    let missing_pdf = existing_dir.join("PDF").join("A-102.pdf");
    let existing_zip = default_zip_path(&existing_dir);
    fs::write(&existing_pdf, b"pdf").unwrap();
    fs::write(&existing_zip, b"zip").unwrap();

    let existing_pdf_s = existing_pdf.to_string_lossy().to_string();
    let missing_pdf_s = missing_pdf.to_string_lossy().to_string();

    let server = FakePipeServer::start(
        "check_conflicts_sheets",
        Arc::new(move |method, params| match method {
            "ping" => ok_ping_with_caps("SampleModel.rvt", &[CAP_ON_CONFLICT, CAP_CANCEL_EXPORT]),
            "batch_export" => {
                if params["export_id"].as_str() == Some("chk-cancel") {
                    return json!({
                        "ok": false,
                        "error": { "code": "CANCELLED", "message": "cancelled in queue" }
                    });
                }
                json!({
                    "ok": true,
                    "result": {
                        "document": "SampleModel.rvt",
                        "out_dir": params["out_dir"].as_str().unwrap_or(""),
                        "dry_run": true,
                        "planned_count": 2,
                        "exported_count": 0,
                        "planned": [
                            { "format": "pdf", "path": existing_pdf_s },
                            { "format": "pdf", "path": missing_pdf_s }
                        ]
                    },
                    "warnings": []
                })
            }
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(54009, "2026", &server.pipe_name, "SampleModel.rvt");
    let _env = ScopedSandboxEnv::enter(&sb);

    let reg = Arc::new(ExportRegistry::new());
    let preset = ExportPreset {
        zip: true,
        ..Default::default()
    };

    // 1. Missing folder without {token} skips batch_export completely
    let empty_dir = sb.work_dir.join("OUT").join("does_not_exist");
    let res_skip = check_export_conflicts_sync(
        reg.register(Some("chk-skip")),
        Some("pid:54009"),
        &preset,
        &empty_dir.to_string_lossy(),
        &[101, 102],
        None,
        Some("chk-skip"),
        None,
    )
    .unwrap();
    assert!(res_skip.existing.is_empty());
    assert!(res_skip.can_rename);
    assert!(!res_skip.cancelled);
    assert!(
        server
            .captured_requests()
            .iter()
            .all(|r| r["method"] != "batch_export"),
        "empty folder must skip batch_export"
    );

    // 2. Populated folder runs dry_run with on_conflict=replace and finds existing PDF + ZIP
    let res_pop = check_export_conflicts_sync(
        reg.register(Some("chk-pop")),
        Some("pid:54009"),
        &preset,
        &existing_dir.to_string_lossy(),
        &[101, 102],
        None,
        Some("chk-pop"),
        None,
    )
    .unwrap();
    assert!(res_pop.can_rename);
    assert!(!res_pop.cancelled);
    assert_eq!(res_pop.planned_count, 2);
    assert_eq!(res_pop.existing.len(), 2);
    assert!(res_pop.existing.contains(&existing_pdf.to_string_lossy().to_string()));
    assert!(res_pop.existing.contains(&existing_zip.to_string_lossy().to_string()));

    let dry_req = server
        .captured_requests()
        .into_iter()
        .find(|r| r["method"] == "batch_export" && r["params"]["export_id"] == "chk-pop")
        .expect("dry_run batch_export not sent");
    assert_eq!(dry_req["params"]["dry_run"], json!(true));
    assert_eq!(dry_req["params"]["on_conflict"], json!("replace"));

    // 3. Cancelled check returns no error with existing: [] and cancelled: true
    let res_cancel = check_export_conflicts_sync(
        reg.register(Some("chk-cancel")),
        Some("pid:54009"),
        &preset,
        &existing_dir.to_string_lossy(),
        &[101, 102],
        None,
        Some("chk-cancel"),
        None,
    )
    .unwrap();
    assert!(res_cancel.existing.is_empty());
    assert!(res_cancel.cancelled);
    assert_eq!(reg.active_count(), 0);
}

#[test]
fn batch_export_with_zip_packs_archive_in_out_dir_even_with_old_bridge() {
    let sb = TempSandbox::new("batch_zip_old_bridge");
    let out_dir = sb.work_dir.join("OUT").join("issue_pack");
    let out_dir_cl = out_dir.clone();

    let server = FakePipeServer::start(
        "batch_zip_old_bridge",
        Arc::new(move |method, params| match method {
            // Simulate an older bridge without capabilities and without returning zip_path
            "ping" => ok_ping("SampleModel.rvt"),
            "batch_export" => {
                let pdf_dir = out_dir_cl.join("PDF");
                fs::create_dir_all(&pdf_dir).unwrap();
                let pdf_file = pdf_dir.join("A-101.pdf");
                fs::write(&pdf_file, b"pdf-data").unwrap();
                json!({
                    "ok": true,
                    "result": {
                        "document": "SampleModel.rvt",
                        "out_dir": params["out_dir"].as_str().unwrap_or(""),
                        "dry_run": false,
                        "selected_count": 1,
                        "planned_count": 1,
                        "exported_count": 1,
                        "exported": [
                            { "format": "pdf", "path": pdf_file.to_string_lossy() }
                        ],
                        "zip_path": null
                    },
                    "warnings": []
                })
            }
            other => json!({ "ok": false, "error": { "message": format!("unexpected {}", other) } }),
        }),
    );
    sb.register_instance(54010, "2024", &server.pipe_name, "SampleModel.rvt");

    let preset_path = sb.write_preset(
        "zip_pd.yaml",
        "schema: export-preset.v1\nid: zip-pd\nname: ZipPD\nscope: sheets\nformats: [pdf]\nfolder_by_format: true\nzip: true\n",
    );

    let out = sb.run_cli(&[
        "export",
        "--profile",
        preset_path.to_str().unwrap(),
        "--out",
        "OUT/issue_pack",
        "--json",
    ]);

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stdout={stdout}");
    let doc: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(doc["ok"], json!(true));

    let expected_zip = out_dir.join("issue_pack.zip");
    assert_eq!(
        doc["zip_path"].as_str(),
        Some(expected_zip.to_string_lossy().as_ref())
    );
    assert!(expected_zip.exists(), "ZIP must be created inside out_dir");

    // Bridge received post.zip = false so an old bridge never writes a stray sibling ZIP
    let reqs = server.captured_requests();
    let exp = reqs
        .iter()
        .find(|r| r["method"] == "batch_export")
        .expect("batch_export not sent");
    assert_eq!(exp["params"]["post"]["zip"], json!(false));
    assert!(
        !sb.work_dir.join("OUT").join("issue_pack.zip").exists(),
        "sibling ZIP outside out_dir must not be created"
    );
}
