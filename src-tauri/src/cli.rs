use crate::{apply_batch_export_zip, disable_bridge_zip, out_dir_has_token, pipe, presets, schedules, update};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "bimplot",
    version,
    about = "Fast Tauri 2 batch exporter & UNIX CLI for Autodesk Revit ({arch++})."
)]
pub struct Cli {
    /// Emit compact machine-readable JSON on stdout
    #[arg(long, global = true)]
    pub json: bool,

    /// Target Revit instance: pid:<n>, <pid>, 2024, 2026
    #[arg(long, global = true)]
    pub target: Option<String>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// List live Revit instances (bimplot bridge or bimmux daemon)
    Targets,

    /// List sheets, views, schedules, DWG setups, phases, and 3D views in the active Revit model
    List {
        /// Include linked Revit models
        #[arg(long)]
        include_links: bool,
    },

    /// List discovered YAML export presets (user & project)
    Presets {
        /// Optional .rvt path to include project-local presets
        #[arg(long)]
        doc_path: Option<String>,
    },

    /// Headless batch export driven by an open YAML preset (compatible with bimplot UI & AI agents)
    Export {
        /// Path to YAML preset file (or preset ID from %LOCALAPPDATA%\bimplot\presets)
        #[arg(short, long)]
        profile: String,

        /// Output directory
        #[arg(short, long)]
        out: PathBuf,

        /// Preview plan without writing files
        #[arg(long)]
        plan: bool,

        /// Optional comma-separated Revit ElementIds to export (defaults to all items in scope)
        #[arg(long, value_delimiter = ',')]
        ids: Vec<i64>,

        /// What to do when files with the same name already exist in the output folder
        #[arg(long, value_enum, default_value_t = pipe::OnConflict::Replace)]
        on_conflict: pipe::OnConflict,
    },

    /// Check for updates or self-update bimplot (GUI + CLI + Revit Bridge) with SHA-256 verification
    Update(update::UpdateArgs),
}

pub fn wants_cli_mode(raw_args: &[String]) -> bool {
    raw_args.iter().skip(1).any(|a| {
        matches!(
            a.as_str(),
            "targets" | "list" | "presets" | "export" | "update" | "-h" | "--help" | "-V" | "--version"
        )
    })
}

pub fn extract_gui_target(raw_args: &[String]) -> Option<String> {
    let mut i = 1;
    while i < raw_args.len() {
        if raw_args[i] == "--target" && i + 1 < raw_args.len() {
            return Some(raw_args[i + 1].clone());
        }
        if let Some(v) = raw_args[i].strip_prefix("--target=") {
            return Some(v.to_string());
        }
        i += 1;
    }
    None
}

pub fn run_cli_main() -> ExitCode {
    update::cleanup_stale_old_files();
    let _ = update::apply_pending_revit_dlls();
    let cli = Cli::parse();
    match run_cli(&cli) {
        Ok(code) => code,
        Err(msg) => {
            if cli.json {
                println!("{}", json!({ "ok": false, "error": msg }));
            } else {
                eprintln!("error: {}", msg);
            }
            ExitCode::from(1)
        }
    }
}

pub fn resolve_output_dir(out: &Path) -> Result<PathBuf, String> {
    let abs = if out.is_absolute() {
        out.to_path_buf()
    } else {
        let cwd = std::env::current_dir()
            .map_err(|e| format!("Failed resolving current directory: {}", e))?;
        cwd.join(out)
    };
    Ok(normalize_lexical_path(&abs))
}

fn normalize_lexical_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn format_ids(ids: &[i64]) -> String {
    ids.iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn make_cli_export_id() -> String {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("cli-{}-{}", std::process::id(), ts_ms)
}

fn norm_path_key(p: &str) -> String {
    p.replace('/', "\\").to_lowercase()
}

fn collect_existing_files_recursive(dir: &Path, out: &mut HashSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_existing_files_recursive(&path, out);
        } else if path.is_file() {
            out.insert(norm_path_key(&path.to_string_lossy()));
        }
    }
}

fn snapshot_existing_paths(out_dir: &Path, make_zip: bool) -> HashSet<String> {
    let mut set = HashSet::new();
    if out_dir.is_dir() {
        collect_existing_files_recursive(out_dir, &mut set);
    }
    if make_zip {
        let zp = schedules::default_zip_path(out_dir);
        if zp.is_file() {
            set.insert(norm_path_key(&zp.to_string_lossy()));
        }
    }
    set
}

fn count_replaced_from_batch_result(res: &Value, pre_existing: &HashSet<String>) -> usize {
    if let Some(n) = res.get("replaced_count").and_then(Value::as_u64) {
        return n as usize;
    }
    if pre_existing.is_empty() {
        return 0;
    }
    let mut matched = HashSet::new();
    if let Some(exported) = res.get("exported").and_then(Value::as_array) {
        for item in exported {
            if let Some(p) = item.get("path").and_then(Value::as_str) {
                let key = norm_path_key(p);
                if pre_existing.contains(&key) {
                    matched.insert(key);
                }
            }
        }
    }
    if let Some(zp) = res.get("zip_path").and_then(Value::as_str) {
        let key = norm_path_key(zp);
        if pre_existing.contains(&key) {
            matched.insert(key);
        }
    }
    matched.len()
}

fn print_replaced_notice(count: usize) {
    if count > 0 {
        let noun = if count == 1 { "file" } else { "files" };
        eprintln!("notice: Replaced {} existing {}.", count, noun);
    }
}

fn run_cli(cli: &Cli) -> Result<ExitCode, String> {
    let Some(cmd) = &cli.command else {
        return Ok(ExitCode::SUCCESS);
    };
    match cmd {
        Commands::Targets => {
            let targets = pipe::probe_targets();
            if cli.json {
                println!("{}", serde_json::to_string(&targets).unwrap());
            } else if targets.is_empty() {
                println!("No live Revit instances found.");
            } else {
                for t in targets {
                    println!(
                        "PID {:<7} Revit {:<5} ({:<7}) {:.1}ms  {}",
                        t.meta.pid,
                        t.meta.revit_version.as_deref().unwrap_or("?"),
                        t.source_bridge,
                        t.ping_ms.unwrap_or(0.0),
                        t.live_active_document.as_deref().unwrap_or("(no document)")
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::List { include_links } => {
            let target = pipe::resolve_target(cli.target.as_deref())?;
            let resp = pipe::call_pipe(
                &target.meta.pipe_name,
                "export_catalog",
                json!({ "limit": 2000, "include_links": include_links, "timeout_ms": 45000 }),
                45000,
            )?;
            let res = resp.get("result").cloned().unwrap_or(Value::Null);
            if cli.json {
                println!("{}", serde_json::to_string(&res).unwrap());
            } else {
                println!(
                    "{} — sheets: {}, views: {}, schedules: {}",
                    res["document"].as_str().unwrap_or("?"),
                    res["sheets_count"].as_u64().unwrap_or(0),
                    res["views"].as_array().map(|a| a.len()).unwrap_or(0),
                    res["schedules_count"].as_u64().unwrap_or(0)
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Presets { doc_path } => {
            let list = presets::list_presets(doc_path.as_deref());
            if cli.json {
                println!("{}", serde_json::to_string(&list).unwrap());
            } else {
                for p in list {
                    println!(
                        "{:<18} {:<24} [{}] {}",
                        p.id,
                        p.name,
                        p.origin.as_deref().unwrap_or("user"),
                        p.source_path.as_deref().unwrap_or("")
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Export {
            profile,
            out,
            plan,
            ids,
            on_conflict,
        } => {
            let p_path = Path::new(profile);
            let preset = if p_path.exists() {
                presets::load_preset_from_path(p_path)?
            } else {
                presets::list_presets(None)
                    .into_iter()
                    .find(|x| {
                        x.id.eq_ignore_ascii_case(profile) || x.name.eq_ignore_ascii_case(profile)
                    })
                    .ok_or_else(|| {
                        format!(
                            "Preset '{}' not found as file or saved preset ID.",
                            profile
                        )
                    })?
            };
            let resolved_out = resolve_output_dir(out)?;
            let resolved_out_str = resolved_out.to_string_lossy().to_string();
            let target = pipe::resolve_target(cli.target.as_deref())?;
            let export_id = make_cli_export_id();

            if preset.scope.eq_ignore_ascii_case("schedules") {
                if *plan {
                    let resp = pipe::call_pipe(
                        &target.meta.pipe_name,
                        "export_catalog",
                        json!({ "limit": 2000, "include_links": preset.naming.include_links, "timeout_ms": 45000 }),
                        45000,
                    )?;
                    let cat = resp.get("result").cloned().unwrap_or(Value::Null);
                    let doc_name = cat
                        .get("document")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string();
                    let all_items: Vec<schedules::ScheduleCatalogItem> = serde_json::from_value(
                        cat.get("schedules").cloned().unwrap_or_else(|| json!([])),
                    )
                    .map_err(|e| e.to_string())?;
                    let items: Vec<schedules::ScheduleCatalogItem> = if ids.is_empty() {
                        all_items
                    } else {
                        let wanted: HashSet<i64> = ids.iter().copied().collect();
                        all_items
                            .into_iter()
                            .filter(|s| wanted.contains(&s.id))
                            .collect()
                    };
                    if !ids.is_empty() && items.is_empty() {
                        return Err(format!(
                            "No schedules matched --ids ({}).",
                            format_ids(ids)
                        ));
                    }

                    let sched_plan = schedules::plan_schedule_exports(
                        &items,
                        &preset.schedule_formats,
                        &preset.schedules,
                        &resolved_out,
                        preset.folder_by_format,
                        preset.zip,
                        *on_conflict,
                    );
                    let mut notices = Vec::new();
                    if *on_conflict == pipe::OnConflict::Rename
                        && sched_plan.renamed_existing_count > 0
                    {
                        notices.push(schedules::format_renamed_existing_notice(
                            sched_plan.renamed_existing_count,
                        ));
                    }
                    let planned_json: Vec<Value> = sched_plan
                        .files
                        .iter()
                        .map(|f| {
                            json!({
                                "format": f.format,
                                "path": f.path.to_string_lossy(),
                                "schedule_id": f.schedule_id
                            })
                        })
                        .collect();
                    let zip_str = sched_plan
                        .zip_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string());

                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string(&json!({
                                "ok": true,
                                "document": doc_name,
                                "out_dir": resolved_out_str,
                                "dry_run": true,
                                "selected_count": items.len(),
                                "planned_count": sched_plan.files.len(),
                                "exported_count": 0,
                                "failed_count": 0,
                                "failures": [],
                                "notices": notices,
                                "planned": planned_json,
                                "zip_path": zip_str,
                                "cancelled": false
                            }))
                            .unwrap()
                        );
                    } else {
                        println!(
                            "Plan {} -> {} (planned={})",
                            doc_name,
                            resolved_out_str,
                            sched_plan.files.len()
                        );
                        for n in &notices {
                            eprintln!("notice: {}", n);
                        }
                    }
                    return Ok(ExitCode::SUCCESS);
                }

                let mut params = json!({ "ids": ids });
                pipe::attach_export_options(&mut params, None, Some(&export_id));
                let out_res = match pipe::call_long_export_raw(
                    &target.meta.pipe_name,
                    "export_schedules_data",
                    params,
                ) {
                    Ok(resp) => {
                        let tables: Vec<schedules::ScheduleTable> = serde_json::from_value(
                            resp.pointer("/result/schedules")
                                .cloned()
                                .unwrap_or(json!([])),
                        )
                        .map_err(|e| e.to_string())?;
                        if !ids.is_empty() && tables.is_empty() {
                            return Err(format!(
                                "No schedules matched --ids ({}).",
                                format_ids(ids)
                            ));
                        }
                        let mut out_res = schedules::export_schedules(
                            &tables,
                            &preset.schedule_formats,
                            &preset.schedules,
                            &resolved_out,
                            preset.folder_by_format,
                            preset.zip,
                            *on_conflict,
                            None,
                        )?;
                        let (warn_failures, warn_notices) = pipe::extract_warnings(&resp);
                        if !warn_failures.is_empty() || !warn_notices.is_empty() {
                            out_res.failures.extend(warn_failures);
                            out_res.notices.extend(warn_notices);
                            out_res.failed_count = out_res.failures.len();
                        }
                        out_res
                    }
                    Err(err) if err.is_cancelled() => {
                        schedules::cancelled_schedule_export_result(&resolved_out)
                    }
                    Err(err) => return Err(err.message),
                };

                let ok = out_res.failed_count == 0;
                if cli.json {
                    let mut val = serde_json::to_value(&out_res).unwrap_or_else(|_| json!({}));
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("ok".to_string(), json!(ok));
                    }
                    println!("{}", serde_json::to_string(&val).unwrap());
                } else {
                    if out_res.cancelled && out_res.failed_count > 0 {
                        println!(
                            "Exported {} schedule files -> {} (cancelled, failed={})",
                            out_res.exported_count, out_res.out_dir, out_res.failed_count
                        );
                    } else if out_res.cancelled {
                        println!(
                            "Exported {} schedule files -> {} (cancelled)",
                            out_res.exported_count, out_res.out_dir
                        );
                    } else if out_res.failed_count > 0 {
                        println!(
                            "Exported {} schedule files -> {} (failed={})",
                            out_res.exported_count, out_res.out_dir, out_res.failed_count
                        );
                    } else {
                        println!(
                            "Exported {} schedule files -> {}",
                            out_res.exported_count, out_res.out_dir
                        );
                    }
                    if *on_conflict == pipe::OnConflict::Replace {
                        print_replaced_notice(out_res.replaced_count);
                    }
                    for n in &out_res.notices {
                        eprintln!("notice: {}", n);
                    }
                    for f in &out_res.failures {
                        eprintln!("failure [{}]: {}", f.format, f.message);
                    }
                }
                return Ok(if ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                });
            }

            pipe::ensure_on_conflict_supported(&target, *on_conflict)?;

            let pre_existing = if !cli.json
                && !*plan
                && *on_conflict == pipe::OnConflict::Replace
                && !out_dir_has_token(&resolved_out_str)
            {
                snapshot_existing_paths(&resolved_out, preset.zip)
            } else {
                HashSet::new()
            };

            let mut params = presets::preset_to_rpc_params(
                &preset,
                &resolved_out_str,
                ids,
                *plan,
            );
            if !*plan && preset.zip {
                disable_bridge_zip(&mut params);
            }
            pipe::attach_export_options(&mut params, Some(*on_conflict), Some(&export_id));
            let mut res = match pipe::call_long_export_raw(
                &target.meta.pipe_name,
                "batch_export",
                params,
            ) {
                Ok(resp) => {
                    let mut finalized = pipe::finalize_batch_export_response(&resp);
                    if !*plan {
                        apply_batch_export_zip(
                            &mut finalized,
                            preset.zip,
                            &resolved_out_str,
                            *on_conflict,
                            None,
                        );
                    }
                    finalized
                }
                Err(err) if err.is_cancelled() => {
                    pipe::cancelled_batch_export_result(&resolved_out_str)
                }
                Err(err) => return Err(err.message),
            };

            let cancelled = res
                .get("cancelled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !cancelled
                && !ids.is_empty()
                && res.get("selected_count").and_then(Value::as_u64) == Some(0)
            {
                return Err(format!(
                    "No items matched --ids ({}) in scope '{}'.",
                    format_ids(ids),
                    preset.scope
                ));
            }

            let failed_count = res.get("failed_count").and_then(Value::as_u64).unwrap_or(0);
            let ok = failed_count == 0;
            if cli.json {
                if let Some(obj) = res.as_object_mut() {
                    obj.insert("ok".to_string(), json!(ok));
                }
                println!("{}", serde_json::to_string(&res).unwrap());
            } else {
                let planned = res["planned_count"].as_u64().unwrap_or(0);
                let exported = res["exported_count"].as_u64().unwrap_or(0);
                if cancelled && failed_count > 0 {
                    println!(
                        "Export {} -> {} (planned={}, exported={}, failed={}, cancelled)",
                        res["document"].as_str().unwrap_or("?"),
                        res["out_dir"].as_str().unwrap_or(""),
                        planned,
                        exported,
                        failed_count
                    );
                } else if cancelled {
                    println!(
                        "Export {} -> {} (planned={}, exported={}, cancelled)",
                        res["document"].as_str().unwrap_or("?"),
                        res["out_dir"].as_str().unwrap_or(""),
                        planned,
                        exported
                    );
                } else if failed_count > 0 {
                    println!(
                        "Export {} -> {} (planned={}, exported={}, failed={})",
                        res["document"].as_str().unwrap_or("?"),
                        res["out_dir"].as_str().unwrap_or(""),
                        planned,
                        exported,
                        failed_count
                    );
                } else {
                    println!(
                        "Export {} -> {} (planned={}, exported={})",
                        res["document"].as_str().unwrap_or("?"),
                        res["out_dir"].as_str().unwrap_or(""),
                        planned,
                        exported
                    );
                }
                if !*plan && *on_conflict == pipe::OnConflict::Replace {
                    let replaced = count_replaced_from_batch_result(&res, &pre_existing);
                    print_replaced_notice(replaced);
                }
                if let Some(notices) = res.get("notices").and_then(Value::as_array) {
                    for n in notices {
                        if let Some(s) = n.as_str() {
                            eprintln!("notice: {}", s);
                        }
                    }
                }
                let mut printed_failure = false;
                if let Some(failures) = res.get("failures").and_then(Value::as_array) {
                    for f in failures {
                        let fmt = f.get("format").and_then(Value::as_str).unwrap_or("export");
                        let msg = f.get("message").and_then(Value::as_str).unwrap_or("");
                        eprintln!("failure [{}]: {}", fmt, msg);
                        printed_failure = true;
                    }
                }
                if failed_count > 0 && !printed_failure {
                    eprintln!(
                        "failure: {} of {} planned item(s) were not exported.",
                        failed_count, planned
                    );
                }
            }
            Ok(if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        Commands::Update(args) => {
            if args.apply_pending {
                let rep = update::apply_pending_revit_dlls();
                if cli.json {
                    println!("{}", serde_json::to_string(&rep).unwrap());
                } else if rep.applied.is_empty() && rep.still_pending.is_empty() {
                    println!("No pending Revit bridge updates.");
                } else {
                    if !rep.applied.is_empty() {
                        println!("Activated Revit bridge for: {}", rep.applied.join(", "));
                    }
                    if !rep.still_pending.is_empty() {
                        println!(
                            "Still pending (close Revit first): {}",
                            rep.still_pending.join(", ")
                        );
                    }
                }
                return Ok(ExitCode::SUCCESS);
            }
            if args.check {
                let st = update::check_for_update(true, args.repo.as_deref());
                if cli.json {
                    println!("{}", serde_json::to_string(&st).unwrap());
                } else if let Some(ref err) = st.error {
                    return Err(err.clone());
                } else if st.update_available {
                    println!(
                        "Update available: v{} -> v{} ({})",
                        st.current_version,
                        st.latest_version.as_deref().unwrap_or("?"),
                        st.release_url.as_deref().unwrap_or("")
                    );
                } else {
                    println!("bimplot v{} is up to date.", st.current_version);
                }
                return Ok(ExitCode::SUCCESS);
            }

            let res = update::install_update(args)?;
            if cli.json {
                println!("{}", serde_json::to_string(&res).unwrap());
            } else if res.already_up_to_date {
                println!("bimplot v{} is already up to date.", res.installed_version);
            } else {
                println!(
                    "Updated bimplot v{} -> v{} ({})",
                    res.previous_version, res.installed_version, res.install_dir
                );
                if !res.revit_updated.is_empty() {
                    println!("Updated Revit bridge: {}", res.revit_updated.join(", "));
                }
                if !res.revit_pending.is_empty() {
                    println!(
                        "Staged Revit bridge (restart Revit to activate): {}",
                        res.revit_pending.join(", ")
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_output_dir_turns_relative_paths_absolute() {
        let cwd = std::env::current_dir().unwrap();
        let resolved = resolve_output_dir(Path::new("OUT/sub/../rel")).unwrap();
        assert!(resolved.is_absolute());
        assert_eq!(resolved, cwd.join("OUT").join("rel"));

        let abs = cwd.join("already_abs");
        assert_eq!(resolve_output_dir(&abs).unwrap(), abs);
    }

    #[test]
    fn cli_parses_on_conflict_and_rejects_unknown_values() {
        let def = Cli::try_parse_from(["bimplot", "export", "--profile", "p", "--out", "o"]).unwrap();
        match def.command.unwrap() {
            Commands::Export { on_conflict, .. } => assert_eq!(on_conflict, pipe::OnConflict::Replace),
            _ => panic!("expected Export"),
        }

        let ren = Cli::try_parse_from([
            "bimplot",
            "export",
            "--profile",
            "p",
            "--out",
            "o",
            "--on-conflict",
            "rename",
        ])
        .unwrap();
        match ren.command.unwrap() {
            Commands::Export { on_conflict, .. } => assert_eq!(on_conflict, pipe::OnConflict::Rename),
            _ => panic!("expected Export"),
        }

        assert!(Cli::try_parse_from([
            "bimplot",
            "export",
            "--profile",
            "p",
            "--out",
            "o",
            "--on-conflict",
            "skip",
        ])
        .is_err());
    }
}
