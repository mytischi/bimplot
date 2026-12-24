# bimplot

Batch export from Revit: sheets to PDF and DWG, the model to IFC, schedules to Excel. Set it up once and use the same settings for the next issue.

[Download](https://github.com/mytischi/bimplot/releases/latest) | [Website](https://archplusplus.com/bimplot/) | Revit 2024–2026, Windows

![bimplot window with a list of sheets ready for export](docs/images/window.png)

## What it makes easier

- **Issuing a set.** Select the sheets once and get PDF, DWG and IFC together, sorted into folders or packed into a ZIP.
- **Paper sizes.** bimplot takes the size from the title block, so mixed A1, A2 and A3 sheets need no manual setup.
- **File names.** Names are built from the sheet number and title. You see them before the export.
- **Schedules.** They go to Excel, CSV or text files. Excel itself is not required.
- **Safety.** bimplot only reads the model and never changes it.

## Install

Paste this into PowerShell. No administrator rights needed.

```powershell
irm https://raw.githubusercontent.com/mytischi/bimplot/main/install.ps1 | iex
```

Restart Revit, open a project and press **bimplot** on the **{arch++}** tab.

## With an AI assistant

Give your assistant [this guide](https://archplusplus.com/bimplot/skill.md) and describe the issue you need:

> Export all A-series sheets to one PDF and separate DWG files. Show me the file names first.

## Learn more

- [Formats, presets and commands](docs/commands.md)
- [How bimplot is built](docs/development.md)
- [Report a problem](https://github.com/mytischi/bimplot/issues)

MIT License. Part of [{arch++}](https://archplusplus.com/).
