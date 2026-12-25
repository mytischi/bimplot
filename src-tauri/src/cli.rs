use crate::{pipe, presets, schedules, update};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
            let target = pipe::resolve_target(cli.target.as_deref())?;
            if preset.scope.eq_ignore_ascii_case("schedules") && !plan {
                let resp = pipe::call_long_export(
                    &target.meta.pipe_name,
                    "export_schedules_data",
                    json!({ "ids": ids }),
                )?;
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
                )?;
                let (warn_failures, warn_notices) = pipe::extract_warnings(&resp);
                if !warn_failures.is_empty() || !warn_notices.is_empty() {
                    out_res.failures.extend(warn_failures);
                    out_res.notices.extend(warn_notices);
                    out_res.failed_count = out_res.failures.len();
                }

                let ok = out_res.failed_count == 0;
                if cli.json {
                    let mut val = serde_json::to_value(&out_res).unwrap_or_else(|_| json!({}));
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("ok".to_string(), json!(ok));
                    }
                    println!("{}", serde_json::to_string(&val).unwrap());
                } else {
                    if out_res.failed_count > 0 {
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

            let params = presets::preset_to_rpc_params(
                &preset,
                &resolved_out.to_string_lossy(),
                ids,
                *plan,
            );
            let resp = pipe::call_long_export(&target.meta.pipe_name, "batch_export", params)?;
            let mut res = pipe::finalize_batch_export_response(&resp);

            if !ids.is_empty() && res.get("selected_count").and_then(Value::as_u64) == Some(0) {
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
                if failed_count > 0 {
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
}
