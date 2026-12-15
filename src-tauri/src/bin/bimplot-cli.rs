//! Console-subsystem companion (`bimplot.com` when installed beside `bimplot.exe`).
//! Guarantees synchronous stdout/stderr & exit codes in PowerShell, cmd, bash, and AI agents
//! while delegating bare `bimplot` invocations cleanly to the GUI `bimplot.exe` with zero hang.

use bimplot_lib::cli::{run_cli_main, wants_cli_mode};
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().collect();
    if wants_cli_mode(&raw_args) {
        return run_cli_main();
    }

    // Launch sibling GUI bimplot.exe detached so terminal returns immediately
    let gui_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("bimplot.exe")));

    if let Some(exe) = gui_exe.filter(|p| p.exists()) {
        match Command::new(&exe).args(&raw_args[1..]).spawn() {
            Ok(_) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: failed launching {}: {}", exe.display(), e);
                ExitCode::from(1)
            }
        }
    } else {
        eprintln!("error: sibling bimplot.exe not found next to bimplot.com");
        ExitCode::from(1)
    }
}
