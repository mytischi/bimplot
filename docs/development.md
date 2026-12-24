# How bimplot is built

## Architecture

```
bimplot.exe (single Tauri 2 + Rust binary)
 ├── GUI mode   (no subcommand)  -> frameless Geist Zen desktop window (RU / EN, Dark / Light)
 ├── CLI mode   (subcommands)    -> targets | list | presets | export (--json, --plan)
 ├── Schedules  (pure Rust)      -> rust_xlsxwriter (.xlsx) + CSV/TXT/MD + ZIP
 └── Named Pipe (JSON-RPC) <---> Bimplot.RevitBridge.dll (Revit 2024 net48 / Revit 2025-2026 net8.0-windows)
```

## Build from Source

```powershell
# 1. Frontend (TypeScript + Vite + offline Geist fonts)
npm install
npm run build

# 2. Revit Bridge (works with local Revit OR Nice3point.Revit.Api NuGet)
dotnet build revit-bridge\Bimplot.RevitBridge.csproj -c Release -p:UseNuGetRevitApi=true

# 3. Install Revit Bridge for Revit 2024 / 2025 / 2026
powershell -ExecutionPolicy Bypass -File revit-bridge\install.ps1

# 4. Tauri 2 + Rust desktop app & CLI
cargo test --manifest-path src-tauri\Cargo.toml
cargo build --release --features custom-protocol --manifest-path src-tauri\Cargo.toml
```
