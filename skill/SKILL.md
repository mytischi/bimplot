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

`bimplot` is a standalone read-only batch exporter and CLI for **Autodesk Revit 2024–2026** (`arch++`). It works completely independently of `bimpipe` (via `Bimplot.RevitBridge.dll`) while also discovering running `bimpipe` Named Pipes automatically.

## 1. Discover Live Revit Instances & Model Catalog

```powershell
bimplot targets --json
bimplot list --target 2026 --json
bimplot list --target 2026 --include-links --json
```

`bimplot list --json` returns real sheets (with `id`, `number`, `name`, `paper`, `section`, `revision`), printable views, schedules (`id`, `name`, `category`, `rows`), `dwg_setups`, `views_3d`, and `phases`. Always inspect `list --json` before picking `dwg.setup`, `ifc.view`, `ifc.phase`, or `--ids`.

## 2. Open YAML Presets (`export-preset.v1.yaml`) — Instant UI Hot-Reload

The fastest way to configure an export for an architect (for example, a regional IFC/PDF standard, DWG issue, or schedule pack) is to write a YAML preset matching `schema/export-preset.v1.json` into a watched preset directory:

- User presets: `%LOCALAPPDATA%\bimplot\presets\<slug>.yaml` (also reads `%LOCALAPPDATA%\bimpipe\presets\`)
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
schedules:
  single_workbook: true
  delimiter: ";" # ";" | "," | "\t"
  encoding: utf8-bom # utf8-bom | utf8 | cp1251
  include_title: true
  include_headers: true
  include_totals: true
```

## 3. Headless Batch Export (Read-Only Safe)

Always run `--plan --json` first to verify resolved filenames and zero collisions before writing files:

```powershell
# List discovered user & project presets
bimplot presets --json

# Dry-run plan (sheets / views / IFC)
bimplot export --target 2026 --profile issue-pd --out D:\BIM\OUT\2026-12-16 --plan --json

# Execute full export or specific Revit ElementIds
bimplot export --target 2026 --profile D:\Project\.bimplot\presets\custom.yaml --ids 869612,779980 --out D:\BIM\OUT\2026-12-16 --json

# Export Revit schedules directly to native XLSX / CSV / TXT / MD (pure Rust, zero Excel)
bimplot export --target 2026 --profile schedules.yaml --out D:\BIM\OUT\schedules --json
```

## 4. Self-Update

```powershell
bimplot update --check --json
bimplot update --json
bimplot update --apply-pending --json
```
