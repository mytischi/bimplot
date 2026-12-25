---
name: bimplot
description: >-
  Automate batch export from Autodesk Revit 2024-2026 (PDF sets with auto TitleBlock/GOST A3x3,
  clean DWG without .pcp, native IFC4/2x3 with UserDefinedPsets & parameter/class mappings,
  PNG/JPG/TIFF, and Excel-free native XLSX/CSV/TXT/MD schedules + ZIP) via `bimplot` CLI and
  live-watched open YAML presets (`export-preset.v1.yaml`). Always use when generating Revit
  export presets for an architect, running headless Revit batch exports, or exporting Revit
  schedules to Excel/Markdown/CSV.
---

# `bimplot` — Revit Batch Export & Open YAML Preset Skill

`bimplot` is a standalone read-only batch exporter and CLI for **Autodesk Revit 2024–2026** (`arch++`). It works completely independently of `bimmux` (via `Bimplot.RevitBridge.dll`) while also discovering running `bimmux` Named Pipes automatically.

## 1. Discover Live Revit Instances & Model Catalog

```powershell
bimplot targets --json
bimplot list --target pid:12345 --json
bimplot list --target pid:12345 --include-links --json
```

When only one Revit session is open, `--target` is optional. When several Revit sessions are open, or several sessions share the same Revit year, omitting `--target` or passing only the year fails and lists each session (`pid`, year, document). Pass `--target pid:<n>` to pick the exact session.

`bimplot list --json` returns real sheets (with `id`, `number`, `name`, `paper`, `section`, `revision`), printable views, schedules (`id`, `name`, `category`, `rows`), `dwg_setups`, `views_3d`, and `phases`. Always inspect `list --json` before picking `dwg.setup`, `ifc.view`, `ifc.phase`, or `--ids`.

## 2. Open YAML Presets (`export-preset.v1.yaml`) — Instant UI Hot-Reload

The fastest way to configure an export for an architect (for example, a regional IFC/PDF standard, DWG issue, or schedule pack) is to write a YAML preset matching `schema/export-preset.v1.json` into a watched preset directory:

- User presets: `%LOCALAPPDATA%\bimplot\presets\<slug>.yaml` (also reads `%LOCALAPPDATA%\bimmux\presets\`)
- Project-local presets: `<rvt_dir>\.bimplot\presets\<slug>.yaml`

The open `bimplot` desktop window watches these folders via `notify` and reloads the preset dropdown immediately — no restart required.

```yaml
schema: export-preset.v1
id: issue-pd
name: "CD Issue (PDF + DWG + IFC)"
scope: sheets # sheets | views | schedules
formats: [pdf, dwg, ifc]
schedule_formats: [xlsx, csv, md]
folder_by_format: true
zip: false
naming:
  template: "{Number}_{Name}" # tokens: {Date}, {Section}, {Number}, {Name}, {Rev}
  transliterate: false
  include_links: false
pdf:
  combine: true
  paper_mode: auto # auto | manual
  paper_format: A3
  orientation: landscape
  zoom: "100" # "100" | "fit"
  color: color # color | grayscale | bw
  vector: true
  raster_dpi: 300
dwg:
  setup: ""
  version: "2018" # 2018 | 2013 | 2010 | 2007
  coordinates: shared # shared | internal
  merged_views: true
  cleanup_pcp: true
ifc:
  version: IFC4RV # IFC4RV | IFC4DTV | IFC2x3CV2
  detail_level: low # extra_low | low | medium | high
  coordinates: shared # shared | project_base | survey | internal
  view: ""
  phase: ""
  space_boundaries: 0 # 0 | 1 | 2
  user_psets_file: ""
  param_mapping_file: ""
  class_mapping_file: ""
  visible_only: true
  export_rooms_in_3d: true
  export_2d_elements: true
  ifc_common_psets: true
  include_site_elevation: true
  # Note: store_ifc_guid was removed; bimplot never modifies the Revit model.
  # Legacy presets that still contain store_ifc_guid load cleanly and ignore it.
schedules:
  single_workbook: true
  delimiter: ";" # ";" | "," | "\t"
  encoding: utf8-bom # utf8-bom | utf8 | cp1251
  include_title: true
  include_headers: true
  include_totals: true
```

## 3. Headless Batch Export (Read-Only Safe)

Always run `--plan --json` first to verify resolved filenames before writing files:

```powershell
# List discovered user & project presets
bimplot presets --json

# Dry-run plan (sheets / views / IFC)
bimplot export --target pid:12345 --profile issue-pd --out D:\BIM\OUT\2026-12-16 --plan --json

# Execute full export or specific Revit ElementIds
bimplot export --target pid:12345 --profile D:\Project\.bimplot\presets\custom.yaml --ids 869612,779980 --out D:\BIM\OUT\2026-12-16 --json

# Keep existing files in the output folder by adding _2, _3... suffixes to new files
bimplot export --target pid:12345 --profile issue-pd --out D:\BIM\OUT\2026-12-16 --on-conflict rename --json

# Export Revit schedules directly to native XLSX / CSV / TXT / MD (pure Rust, zero Excel)
bimplot export --target pid:12345 --profile schedules.yaml --out D:\BIM\OUT\schedules --json
```

### Exit codes, failures and filenames

- **Exit codes**: `0` on full success, `--plan` dry run, or a cancelled export with no real failures; `1` on errors, when `--ids` matches nothing, or when any item fails (`failed_count > 0`).
- **Failures and notices**: in text mode, failures and notices print to `stderr` (including a notice with the count when existing files were replaced). With `--json`, `stdout` receives one JSON document with `ok` (`false` when `failed_count > 0`), `cancelled` (`boolean`), `failed_count`, `failures` (`[{"format","message"}]`), and `notices` (`string[]`).
- **Existing files (`--on-conflict`)**: accepts `replace` (default, overwrites existing files) or `rename` (keeps existing files and adds `_2`, `_3`, ... suffixes to new files, including `schedules.xlsx` and ZIP archives). With `--plan`, nothing is written. For sheets and views, `--on-conflict rename` requires a bridge advertising the `on_conflict` capability; older bridges fail fast with an update message instead of overwriting files.
- **Automatic `_2` suffixes**: colliding filenames within one run (including schedules whose sanitized names match case-insensitively) always get automatic `_2`, `_3`, ... suffixes instead of overwriting earlier files.
- **Relative `--out`**: relative output paths are resolved against the caller's current directory before being sent to Revit.

## 4. Self-Update

```powershell
bimplot update --check --json
bimplot update --json
bimplot update --apply-pending --json
```
