# Formats, presets and commands

- **100% standalone** — ships with its own read-only C# Revit Bridge (`Bimplot.RevitBridge`) and ribbon button in `{arch++}`, requiring zero external plugins or Microsoft Excel.
- **Native multi-format export** — `PDF` (auto TitleBlock incl. GOST `A3×3` or manual paper/orientation, combined album), `DWG` (live setups, AutoCAD 2007–2018, silent `.pcp` cleanup), `IFC` (full Revit IFC Exporter options: `IFC4RV`/`IFC4DTV`/`IFC2x3CV2`, detail level, coordinates, 3D view, phase, `.txt` Psets/parameter/class mappings), `PNG/JPG/TIFF`, and native **pure-Rust Schedules** (`XLSX` via `rust_xlsxwriter`, `CSV` with UTF-8 BOM/CP1251, `TXT`, `MD`) + `ZIP`.
- **Open YAML Presets (`export-preset.v1`)** — watched live on disk (`%LOCALAPPDATA%\bimplot\presets\`, `%LOCALAPPDATA%\bimmux\presets\`, `<project>\.bimplot\presets\`). Any human or AI agent can drop a YAML preset and it immediately appears in the UI dropdown and works headlessly from the CLI.
- **Seamless `bimmux` interop** — automatically connects to either `Bimplot.RevitBridge` or an existing `Bimmux.RevitDaemon` Named Pipe.

## CLI Usage

```powershell
# List live Revit instances
bimplot targets --json

# Inspect sheets, views, schedules, DWG setups, 3D views & phases
bimplot list --target pid:12345 --json

# List discovered user & project YAML presets
bimplot presets --json

# Dry-run plan or execute headless batch export from an open YAML preset
bimplot export --target pid:12345 --profile default --out D:\BIM\OUT\2026-12-15 --plan --json
bimplot export --target pid:12345 --profile D:\Project\.bimplot\presets\custom.yaml --ids 869612,779980 --out D:\BIM\OUT\2026-12-15
bimplot export --target pid:12345 --profile default --out D:\BIM\OUT\2026-12-15 --on-conflict rename

# Check or apply self-updates (GUI + CLI + Revit Bridge with SHA-256 verification)
bimplot update --check
bimplot update
bimplot update --from path\to\bimplot-windows-x64.zip
```

## Targets, output and exit codes

- **Multiple Revit sessions**: when more than one Revit session is open, omitting `--target` returns an error listing each session (`pid`, year, active document). If several sessions share the same Revit year, `--target 2026` also returns an error. Pass `--target pid:<n>` to select one session.
- **Output paths**: relative `--out` paths are resolved against your current working directory before being sent to Revit.
- **Duplicate filenames**: colliding filenames in one export run (including schedules whose sanitized names match case-insensitively) get automatic `_2`, `_3`, ... suffixes instead of overwriting earlier files.
- **Existing files in the output folder (`--on-conflict`)**: defaults to `replace` so scheduled exports overwrite earlier files as before (in text mode, a single notice prints how many existing files were replaced). Pass `--on-conflict rename` to keep existing files intact and add `_2`, `_3`, ... suffixes to new files (including `schedules.xlsx` and ZIP archives). With `--plan`, nothing is written to disk. Using `--on-conflict rename` for sheets or views requires an updated Revit bridge; older bridges return an error instead of overwriting files.
- **Files beside a DWG**: images placed on a sheet (logos, scans, schedule thumbnails) are saved next to the DWG, which links them by name, so send them together. Sheets of one model share these images. With `merged_views: false`, xrefs are named after the sheet, for example `A101_Plan-<view>.dwg`.
- **Cancelling an export**: cancelling stops before the next file, finishes the file currently being written, keeps files already written, and skips ZIP creation. Unreached files are not counted in `failed_count`.
- **Exit codes and failures**: exit code is `0` when all items succeed, on a `--plan` dry run, or when a cancelled export had no real failures. Exit code is `1` on errors, when `--ids` matches nothing, or when any item fails (`failed_count > 0`). In text mode, failures and notices print to `stderr`. With `--json`, `stdout` receives one JSON document containing `ok` (`false` when `failed_count > 0`), `cancelled`, `failed_count`, `failures`, and `notices`.
- **Read-only IFC**: `ifc.store_ifc_guid` has been removed because `bimplot` never writes back to the Revit model. Older presets that still include `store_ifc_guid` load without errors and ignore the key.
