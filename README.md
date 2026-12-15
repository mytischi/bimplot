# bimplot

Fast, zen Tauri 2 batch exporter and UNIX CLI for **Autodesk Revit 2024 / 2025 / 2026** by `{arch++}`.

- **100% standalone** — ships with its own read-only C# Revit Bridge (`Bimplot.RevitBridge`) and ribbon button in `{arch++}`, requiring zero external plugins or Microsoft Excel.
- **Native multi-format export** — `PDF` (auto TitleBlock incl. GOST `A3×3` or manual paper/orientation, combined album), `DWG` (live setups, AutoCAD 2007–2018, silent `.pcp` cleanup), `IFC` (full Revit IFC Exporter options: `IFC4RV`/`IFC4DTV`/`IFC2x3CV2`, detail level, coordinates, 3D view, phase, `.txt` Psets/parameter/class mappings), `PNG/JPG/TIFF`, and native **pure-Rust Schedules** (`XLSX` via `rust_xlsxwriter`, `CSV` with UTF-8 BOM/CP1251, `TXT`, `MD`) + `ZIP`.
- **Open YAML Presets (`export-preset.v1`)** — watched live on disk (`%LOCALAPPDATA%\bimplot\presets\`, `%LOCALAPPDATA%\bimpipe\presets\`, `<project>\.bimplot\presets\`). Any human or AI agent can drop a YAML preset and it immediately appears in the UI dropdown and works headlessly from the CLI.
- **Seamless `bimpipe` interop** — automatically connects to either `Bimplot.RevitBridge` or an existing `Bimpipe.RevitDaemon` Named Pipe.

## Architecture

```
bimplot.exe (single Tauri 2 + Rust binary)
 ├── GUI mode   (no subcommand)  -> frameless Geist Zen desktop window (RU / EN, Dark / Light)
 ├── CLI mode   (subcommands)    -> targets | list | presets | export (--json, --plan)
 ├── Schedules  (pure Rust)      -> rust_xlsxwriter (.xlsx) + CSV/TXT/MD + ZIP
 └── Named Pipe (JSON-RPC) <---> Bimplot.RevitBridge.dll (Revit 2024 net48 / Revit 2025-2026 net8.0-windows)
```

## CLI Usage

```powershell
# List live Revit instances
bimplot targets --json

# Inspect sheets, views, schedules, DWG setups, 3D views & phases
bimplot list --target 2026 --json

# List discovered user & project YAML presets
bimplot presets --json

# Dry-run plan or execute headless batch export from an open YAML preset
bimplot export --target 2026 --profile cd-issue --out D:\BIM\OUT\2026-12-15 --plan --json
bimplot export --target 2026 --profile D:\Project\.bimplot\presets\custom.yaml --ids 869612,779980 --out D:\BIM\OUT\2026-12-15

# Check or apply self-updates (GUI + CLI + Revit Bridge with SHA-256 verification)
bimplot update --check
bimplot update
bimplot update --from path\to\bimplot-windows-x64.zip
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

## License

MIT — Copyright (c) 2026 `{arch++}`
