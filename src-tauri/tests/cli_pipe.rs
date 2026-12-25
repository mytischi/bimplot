#![cfg(windows)]

use serde_json::{json, Value};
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

                // Wrap the raw handle in File for convenient buffered I/O.
                let mut file = unsafe { File::from_raw_handle(raw as RawHandle) };
                let mut line = String::new();
                let read_ok = {
                    let mut reader = BufReader::new(&file);
                    reader.read_line(&mut line).unwrap_or(0) > 0
                };
                if read_ok {
                    if let Ok(req) = serde_json::from_str::<Value>(&line) {
                        reqs_bg.lock().unwrap().push(req.clone());
                        let id = req.get("id").and_then(Value::as_str).unwrap_or("0");
                        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                        let mut resp = handler(method, &params);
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
                    FlushFileBuffers(raw);
                    DisconnectNamedPipe(raw);
                }
                drop(file);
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
