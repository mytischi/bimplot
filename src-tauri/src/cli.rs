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
    /// List live Revit instances (bimplot bridge or bimpipe daemon)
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
        Ok(()) => ExitCode::SUCCESS,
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

fn run_cli(cli: &Cli) -> Result<(), String> {
    let Some(cmd) = &cli.command else {
        return Ok(());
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
            Ok(())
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
            Ok(())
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
            Ok(())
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
            let target = pipe::resolve_target(cli.target.as_deref())?;
            if preset.scope.eq_ignore_ascii_case("schedules") && !plan {
                let resp = pipe::call_pipe(
                    &target.meta.pipe_name,
                    "export_schedules_data",
                    json!({ "ids": ids }),
                    60000,
                )?;
                let tables: Vec<schedules::ScheduleTable> = serde_json::from_value(
                    resp.pointer("/result/schedules")
                        .cloned()
                        .unwrap_or(json!([])),
                )
                .map_err(|e| e.to_string())?;
                let out_res = schedules::export_schedules(
                    &tables,
                    &preset.schedule_formats,
                    &preset.schedules,
                    out,
                    preset.folder_by_format,
                    preset.zip,
                )?;
                if cli.json {
                    println!("{}", serde_json::to_string(&out_res).unwrap());
                } else {
                    println!(
                        "Exported {} schedule files -> {}",
                        out_res.exported_count, out_res.out_dir
                    );
                }
                return Ok(());
            }

            let params =
                presets::preset_to_rpc_params(&preset, &out.to_string_lossy(), ids, *plan);
            let resp = pipe::call_pipe(&target.meta.pipe_name, "batch_export", params, 600000)?;
            let res = resp.get("result").cloned().unwrap_or(Value::Null);
            if cli.json {
                println!("{}", serde_json::to_string(&res).unwrap());
            } else {
                println!(
                    "Export {} -> {} (planned={}, exported={})",
                    res["document"].as_str().unwrap_or("?"),
                    res["out_dir"].as_str().unwrap_or(""),
                    res["planned_count"].as_u64().unwrap_or(0),
                    res["exported_count"].as_u64().unwrap_or(0)
                );
            }
            Ok(())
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
                return Ok(());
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
                return Ok(());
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
            Ok(())
        }
    }
}
