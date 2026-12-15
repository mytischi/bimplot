#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use bimplot_lib::cli::{extract_gui_target, run_cli_main, wants_cli_mode};
use bimplot_lib::run_gui;
use std::process::ExitCode;

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().collect();
    if wants_cli_mode(&raw_args) {
        return run_cli_main();
    }

    let target = extract_gui_target(&raw_args);
    run_gui(target);
    ExitCode::SUCCESS
}
