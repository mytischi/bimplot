using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Security.Cryptography;
using Autodesk.Revit.DB;

namespace Bimplot.RevitBridge
{
    /// <summary>
    /// Complete Read-Only batch exporter for bimplot ({arch++}):
    /// - PDF: Auto paper size from TitleBlock (incl. GOST multi-sheet formats) OR Manual (A0-A4 + orientation),
    ///   Zoom (100% / Fit), Placement (Center / Offset), Vector/Raster, Color/Grayscale/BW, DPI, Hide* flags, Combine & CombineBy.
    /// - DWG: Predefined DWG Setup, AutoCAD 2007-2018, Shared/Internal coords, MergedViews, silent .pcp cleanup.
    /// - IFC: Full Revit IFC Exporter options (IFC4 RV / DTV / 2x3, LOD, SitePlacement, 3D View, Phase, SpaceBoundaries,
    ///   UserDefinedPsets .txt, ParameterMapping .txt, ClassMapping .txt, 3D Rooms, 2D Grids, Common Psets, IfcSite, IFC GUID).
    /// - Images: PNG / JPG / TIFF (width px, DPI).
    /// - Schedules: Full structured table extraction (Header, Body, Summary) for Rust XLSX / CSV / TXT / MD writers.
    /// </summary>
    internal static class PlotExporter
    {
        private sealed class CandidateItem
        {
            public Document SourceDoc { get; set; }
            public string LinkName { get; set; }
            public View View { get; set; }
            public ViewSheet Sheet => View as ViewSheet;
            public ViewSchedule Schedule => View as ViewSchedule;
            public double WidthMm { get; set; }
            public double HeightMm { get; set; }
            public string PaperLabel { get; set; }
            public string Orientation { get; set; }
            public FamilyInstance TitleBlock { get; set; }
        }

        public static Dictionary<string, object> BuildCatalog(Document doc, Dictionary<string, object> paramObj)
        {
            if (doc == null)
                throw new InvalidOperationException("No active Revit document is open.");

            int limit = JsonCodec.GetInt(paramObj, "limit", 2000);
            bool includeLinks = JsonCodec.GetBool(paramObj, "include_links", false);

            var projInfo = new Dictionary<string, object>(StringComparer.Ordinal);
            if (doc.ProjectInformation != null)
            {
                var pi = doc.ProjectInformation;
                projInfo["project_number"] = pi.Number ?? string.Empty;
                projInfo["project_name"] = pi.Name ?? string.Empty;
                projInfo["building_name"] = pi.BuildingName ?? string.Empty;
                projInfo["client_name"] = pi.ClientName ?? string.Empty;
                projInfo["issue_date"] = pi.IssueDate ?? string.Empty;
                projInfo["status"] = pi.Status ?? string.Empty;
            }

            var viewSets = new List<object>();
            foreach (ViewSheetSet vss in new FilteredElementCollector(doc).OfClass(typeof(ViewSheetSet)))
            {
                viewSets.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                {
                    ["id"] = vss.Id.Value,
                    ["name"] = vss.Name ?? string.Empty,
                    ["count"] = vss.Views != null ? vss.Views.Size : 0
                });
            }

            var dwgSetups = new List<string>();
            foreach (ExportDWGSettings s in new FilteredElementCollector(doc).OfClass(typeof(ExportDWGSettings)))
                if (!string.IsNullOrEmpty(s.Name)) dwgSetups.Add(s.Name);
            dwgSetups.Sort(StringComparer.OrdinalIgnoreCase);

            var phases = new List<string>();
            foreach (Phase ph in doc.Phases)
            {
                if (!string.IsNullOrEmpty(ph.Name))
                    phases.Add(ph.Name);
            }

            var sheets = new List<object>();
            var views = new List<object>();
            var views3d = new List<string>();
            var schedules = new List<object>();

            CollectCatalogFromDoc(doc, null, limit, sheets, views, views3d, schedules);

            if (includeLinks)
            {
                foreach (RevitLinkInstance link in new FilteredElementCollector(doc).OfClass(typeof(RevitLinkInstance)))
                {
                    var linkDoc = link.GetLinkDocument();
                    if (linkDoc == null) continue;
                    CollectCatalogFromDoc(linkDoc, linkDoc.Title ?? link.Name, limit, sheets, views, views3d, schedules);
                }
            }

            views3d.Sort(StringComparer.OrdinalIgnoreCase);

            return new Dictionary<string, object>(StringComparer.Ordinal)
            {
                ["document"] = doc.Title ?? string.Empty,
                ["path"] = doc.PathName ?? string.Empty,
                ["is_read_only"] = doc.IsReadOnly,
                ["project_info"] = projInfo,
                ["view_sheet_sets"] = viewSets,
                ["dwg_setups"] = dwgSetups,
                ["phases"] = phases,
                ["views_3d"] = views3d,
                ["sheets_count"] = sheets.Count,
                ["sheets"] = sheets,
                ["views_count"] = views.Count,
                ["views"] = views,
                ["schedules_count"] = schedules.Count,
                ["schedules"] = schedules
            };
        }

        private static void CollectCatalogFromDoc(
            Document doc,
            string linkName,
            int limit,
            List<object> sheets,
            List<object> views,
            List<string> views3d,
            List<object> schedules)
        {
            var titleBlocksBySheet = CollectTitleBlocksBySheet(doc);

            var allSheets = new FilteredElementCollector(doc)
                .OfClass(typeof(ViewSheet))
                .Cast<ViewSheet>()
                .Where(s => !s.IsTemplate)
                .OrderBy(s => s.SheetNumber ?? string.Empty, Comparer<string>.Create(FileNaming.NaturalCompare))
                .ToList();

            foreach (var sh in allSheets)
            {
                if (sheets.Count >= limit) break;
                var cand = BuildCandidate(doc, sh, linkName, titleBlocksBySheet);
                sheets.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                {
                    ["id"] = sh.Id.Value,
                    ["number"] = sh.SheetNumber ?? string.Empty,
                    ["name"] = sh.Name ?? string.Empty,
                    ["section"] = GuessSectionParam(sh),
                    ["revision"] = sh.get_Parameter(BuiltInParameter.SHEET_CURRENT_REVISION)?.AsString() ?? string.Empty,
                    ["current_revision"] = sh.get_Parameter(BuiltInParameter.SHEET_CURRENT_REVISION)?.AsString() ?? string.Empty,
                    ["paper"] = cand.PaperLabel,
                    ["orientation"] = cand.Orientation,
                    ["width_mm"] = Math.Round(cand.WidthMm, 1),
                    ["height_mm"] = Math.Round(cand.HeightMm, 1),
                    ["link"] = linkName ?? string.Empty
                });
            }

            foreach (View v in new FilteredElementCollector(doc).OfClass(typeof(View)))
            {
                if (v == null || v.IsTemplate || v is ViewSheet) continue;

                if (v is View3D v3d && linkName == null && !string.IsNullOrEmpty(v3d.Name))
                    views3d.Add(v3d.Name);

                if (v is ViewSchedule vs && !vs.IsTitleblockRevisionSchedule && !vs.IsInternalKeynoteSchedule)
                {
                    if (schedules.Count < limit)
                    {
                        string catName = string.Empty;
                        try
                        {
                            if (vs.Definition != null && vs.Definition.CategoryId != ElementId.InvalidElementId)
                                catName = Category.GetCategory(doc, vs.Definition.CategoryId)?.Name ?? string.Empty;
                        }
                        catch { }

                        schedules.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                        {
                            ["id"] = vs.Id.Value,
                            ["name"] = vs.Name ?? string.Empty,
                            ["category"] = catName,
                            ["rows"] = 0,
                            ["cols"] = 0,
                            ["link"] = linkName ?? string.Empty
                        });
                    }
                }
                else if (v.CanBePrinted && views.Count < limit)
                {
                    views.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                    {
                        ["id"] = v.Id.Value,
                        ["name"] = v.Name ?? string.Empty,
                        ["type"] = v.ViewType.ToString(),
                        ["view_type"] = v.ViewType.ToString(),
                        ["scale"] = v.Scale,
                        ["link"] = linkName ?? string.Empty
                    });
                }
            }
        }

        private static string GuessSectionParam(ViewSheet sh)
        {
            string[] candidates =
            {
                "ADSK_Штамп Раздел проекта",
                "ADSK_Раздел",
                "Раздел проекта",
                "Раздел",
                "Sheet Folder",
                "Discipline"
            };
            foreach (var name in candidates)
            {
                if (TryReadElementParam(sh, name, out string val) && !string.IsNullOrWhiteSpace(val))
                    return val.Trim();
            }
            return string.Empty;
        }

        public static Dictionary<string, object> ExtractSchedulesData(
            Document doc,
            Dictionary<string, object> paramObj,
            Func<bool> isCancelled = null)
        {
            var expectedDocObj = JsonCodec.GetObject(paramObj, "expected_document");
            if (expectedDocObj != null)
                DocumentMatcher.EnsureMatches(expectedDocObj, doc?.Title, doc?.PathName, hasActiveDocument: doc != null);

            if (doc == null)
                throw new InvalidOperationException("No active Revit document is open.");

            Units docUnits = null;
            try { docUnits = doc.GetUnits(); } catch { }
            string decimalSymbol = ResolveDecimalSymbol(docUnits);
            string digitGroupingSymbol = ResolveDigitGroupingSymbol(docUnits);

            var explicitIds = new HashSet<long>();
            var idList = JsonCodec.GetList(paramObj, "ids");
            if (idList != null)
                foreach (var obj in idList)
                    try { explicitIds.Add(Convert.ToInt64(obj)); } catch { }

            bool cancelled = false;
            var outSchedules = new List<object>();
            foreach (ViewSchedule vs in new FilteredElementCollector(doc).OfClass(typeof(ViewSchedule)).Cast<ViewSchedule>())
            {
                if (vs == null || vs.IsTemplate || vs.IsTitleblockRevisionSchedule || vs.IsInternalKeynoteSchedule)
                    continue;
                if (explicitIds.Count > 0 && !explicitIds.Contains(vs.Id.Value))
                    continue;
                if (IsCancelled(isCancelled))
                {
                    cancelled = true;
                    break;
                }

                var table = vs.GetTableData();
                string title = vs.Name ?? string.Empty;
                var headers = new List<string>();
                var rows = new List<List<string>>();
                var totals = new List<string>();
                int bodyColCount = -1;

                if (table != null)
                {
                    var hdrSec = table.GetSectionData(SectionType.Header);
                    if (hdrSec != null && hdrSec.NumberOfRows > 0 && hdrSec.NumberOfColumns > 0)
                    {
                        string t0 = vs.GetCellText(SectionType.Header, hdrSec.FirstRowNumber, hdrSec.FirstColumnNumber);
                        if (!string.IsNullOrWhiteSpace(t0)) title = t0.Trim();
                    }

                    var body = table.GetSectionData(SectionType.Body);
                    if (body != null)
                    {
                        bodyColCount = body.NumberOfColumns;
                        if (body.NumberOfRows > 0 && body.NumberOfColumns > 0)
                        {
                            int r0 = body.FirstRowNumber;
                            int rLast = body.LastRowNumber;
                            int c0 = body.FirstColumnNumber;
                            int cLast = body.LastColumnNumber;

                            // Row 0 of Body is usually the column headers when ShowHeaders is enabled
                            int dataStart = r0;
                            if (vs.Definition != null && vs.Definition.ShowHeaders && r0 <= rLast)
                            {
                                for (int c = c0; c <= cLast; c++)
                                    headers.Add((vs.GetCellText(SectionType.Body, r0, c) ?? string.Empty).Trim());
                                dataStart = r0 + 1;
                            }

                            for (int r = dataStart; r <= rLast; r++)
                            {
                                var row = new List<string>();
                                bool anyText = false;
                                for (int c = c0; c <= cLast; c++)
                                {
                                    string cell = (vs.GetCellText(SectionType.Body, r, c) ?? string.Empty).Trim();
                                    if (!string.IsNullOrEmpty(cell)) anyText = true;
                                    row.Add(cell);
                                }
                                if (anyText) rows.Add(row);
                            }
                        }
                    }

                    var sumSec = table.GetSectionData(SectionType.Summary);
                    if (sumSec != null && sumSec.NumberOfRows > 0 && sumSec.NumberOfColumns > 0)
                    {
                        for (int c = sumSec.FirstColumnNumber; c <= sumSec.LastColumnNumber; c++)
                            totals.Add((vs.GetCellText(SectionType.Summary, sumSec.FirstRowNumber, c) ?? string.Empty).Trim());
                    }
                }

                List<string> columnKinds = null;
                if (vs.Definition != null && bodyColCount >= 0)
                {
                    var kinds = new List<string>();
                    foreach (var fieldId in vs.Definition.GetFieldOrder())
                    {
                        var field = vs.Definition.GetField(fieldId);
                        if (field == null || field.IsHidden)
                            continue;
                        kinds.Add(ClassifyScheduleField(doc, field));
                    }
                    if (kinds.Count == bodyColCount)
                        columnKinds = kinds;
                }

                var schedEntry = new Dictionary<string, object>(StringComparer.Ordinal)
                {
                    ["id"] = vs.Id.Value,
                    ["name"] = vs.Name ?? string.Empty,
                    ["title"] = title,
                    ["headers"] = headers,
                    ["rows"] = rows,
                    ["totals"] = totals,
                    ["decimal_symbol"] = decimalSymbol,
                    ["digit_grouping_symbol"] = digitGroupingSymbol
                };
                if (columnKinds != null)
                    schedEntry["column_kinds"] = columnKinds;

                outSchedules.Add(schedEntry);
            }

            if (!cancelled && IsCancelled(isCancelled))
                cancelled = true;

            return new Dictionary<string, object>(StringComparer.Ordinal)
            {
                ["document"] = doc.Title ?? string.Empty,
                ["cancelled"] = cancelled,
                ["schedules"] = outSchedules
            };
        }

        private static string ResolveDecimalSymbol(Units units)
        {
            if (units == null) return ".";
            switch (units.DecimalSymbol)
            {
                case DecimalSymbol.Comma: return ",";
                case DecimalSymbol.Dot: return ".";
                default: return ".";
            }
        }

        private static string ResolveDigitGroupingSymbol(Units units)
        {
            if (units == null) return string.Empty;
            switch (units.DigitGroupingSymbol)
            {
                case DigitGroupingSymbol.Dot: return ".";
                case DigitGroupingSymbol.Comma: return ",";
                case DigitGroupingSymbol.Space: return " ";
                case DigitGroupingSymbol.Apostrophe: return "'";
                default: return string.Empty;
            }
        }

        private static bool IsNumericSpec(ForgeTypeId spec)
        {
            if (spec == null || spec.Empty()) return false;
            if (UnitUtils.IsMeasurableSpec(spec)) return true;
            if (spec.Equals(SpecTypeId.Number)) return true;
            if (spec.Equals(SpecTypeId.Int.Integer)) return true;
            if (spec.Equals(SpecTypeId.Int.NumberOfPoles)) return true;
            return false;
        }

        private static string ClassifyScheduleField(Document doc, ScheduleField field)
        {
            if (field == null) return "text";
            if (field.IsCombinedParameterField || field.FieldType == ScheduleFieldType.CombinedParameter)
                return "text";
            if (field.FieldType == ScheduleFieldType.Count || field.FieldType == ScheduleFieldType.HostCount)
                return "number";

            try
            {
                var spec = field.GetSpecTypeId();
                if (IsNumericSpec(spec))
                    return "number";
            }
            catch { }

            try
            {
                var paramId = field.ParameterId;
                if (paramId != null && paramId != ElementId.InvalidElementId && paramId.Value > 0)
                {
                    if (doc.GetElement(paramId) is ParameterElement pe)
                    {
                        var dataType = pe.GetDefinition()?.GetDataType();
                        if (IsNumericSpec(dataType))
                            return "number";
                    }
                }
            }
            catch { }

            return "text";
        }

        public static Dictionary<string, object> Execute(
            Document doc,
            Dictionary<string, object> paramObj,
            List<Dictionary<string, object>> warnings,
            Func<bool> isCancelled = null)
        {
            var expectedDocObj = JsonCodec.GetObject(paramObj, "expected_document");
            if (expectedDocObj != null)
                DocumentMatcher.EnsureMatches(expectedDocObj, doc?.Title, doc?.PathName, hasActiveDocument: doc != null);

            if (doc == null)
                throw new InvalidOperationException("No active Revit document is open.");

            bool dryRun = JsonCodec.GetBool(paramObj, "dry_run", false);
            string onConflict = (JsonCodec.GetString(paramObj, "on_conflict", "replace") ?? "replace").Trim().ToLowerInvariant();
            bool renameOnConflict = string.Equals(onConflict, "rename", StringComparison.Ordinal);

            string rawOutDir = JsonCodec.GetString(paramObj, "out_dir", string.Empty);
            if (string.IsNullOrWhiteSpace(rawOutDir))
                throw new InvalidOperationException("'out_dir' is required for batch_export.");

            var now = DateTime.Now;
            string outDir = Path.GetFullPath(ExpandGlobalTokens(rawOutDir, doc, now));

            var selObj = JsonCodec.GetObject(paramObj, "selection") ?? new Dictionary<string, object>(StringComparer.Ordinal);
            var nameObj = JsonCodec.GetObject(paramObj, "naming") ?? new Dictionary<string, object>(StringComparer.Ordinal);
            var fmtsObj = JsonCodec.GetObject(paramObj, "formats") ?? new Dictionary<string, object>(StringComparer.Ordinal);
            var postObj = JsonCodec.GetObject(paramObj, "post") ?? new Dictionary<string, object>(StringComparer.Ordinal);

            string kind = (JsonCodec.GetString(selObj, "kind", "sheets") ?? "sheets").Trim().ToLowerInvariant();
            string viewSetName = JsonCodec.GetString(selObj, "view_set", string.Empty);
            bool includeLinks = JsonCodec.GetBool(selObj, "include_links", false);
            var explicitIds = new HashSet<long>();
            var idList = JsonCodec.GetList(selObj, "ids");
            if (idList != null)
                foreach (var obj in idList)
                    try { explicitIds.Add(Convert.ToInt64(obj)); } catch { }

            string namingTpl = JsonCodec.GetString(nameObj, "template", "{Sheet Number}_{Sheet Name}");
            string folderBy = JsonCodec.GetString(nameObj, "folder_by", string.Empty);
            bool translit = JsonCodec.GetBool(nameObj, "transliterate", false);
            string sanitize = JsonCodec.GetString(nameObj, "sanitize", "_") ?? "_";

            var pdfCfg = JsonCodec.GetObject(fmtsObj, "pdf");
            var dwgCfg = JsonCodec.GetObject(fmtsObj, "dwg");
            var imgCfg = JsonCodec.GetObject(fmtsObj, "images");
            var ifcCfg = JsonCodec.GetObject(fmtsObj, "ifc");

            bool pdfOn = pdfCfg != null && JsonCodec.GetBool(pdfCfg, "enabled", true);
            bool dwgOn = dwgCfg != null && JsonCodec.GetBool(dwgCfg, "enabled", true);
            bool imgOn = imgCfg != null && JsonCodec.GetBool(imgCfg, "enabled", true);
            bool ifcOn = ifcCfg != null && JsonCodec.GetBool(ifcCfg, "enabled", true);

            if (!pdfOn && !dwgOn && !imgOn && !ifcOn)
                pdfOn = true;

            var selected = FileNaming.SortDeterministic(
                CollectCandidates(doc, kind, viewSetName, explicitIds, includeLinks),
                c => c.Sheet?.SheetNumber ?? c.View.Name ?? string.Empty,
                c => c.LinkName ?? string.Empty,
                c => c.View.Id.Value);

            var plannedFiles = new List<object>();
            var exportedFiles = new List<object>();
            var auxiliaryFiles = new List<string>();
            var missingTokens = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var reserver = renameOnConflict ? new PathReserver(File.Exists) : new PathReserver();
            int plannedExistingConflictRenames = 0;
            int existingConflictRenames = 0;

            var pdfJobs = new List<(CandidateItem Item, string Dest, string FinalStem, bool RenamedForExisting)>();
            var pdfCombineJobs = new List<(Document SourceDoc, List<ElementId> Ids, bool IsSheet, string Dest, string FinalStem, bool RenamedForExisting)>();
            var dwgJobs = new List<(CandidateItem Item, string Dest, bool RenamedForExisting)>();
            var imgJobs = new List<(CandidateItem Item, string Dest, string Ext, bool RenamedForExisting)>();
            (bool Enabled, string Dest, string FinalStem, bool RenamedForExisting) ifcJob = (false, null, null, false);

            // Phase 1: Plan & reserve every destination path across all formats so dry_run matches
            // the real run identically and DWG xrefs cannot collide with any planned output file.

            // 1. Plan PDF export
            if (pdfOn && selected.Count > 0)
            {
                bool combine = JsonCodec.GetBool(pdfCfg, "combine", false);
                bool combineOnly = JsonCodec.GetBool(pdfCfg, "combine_only", false);
                string combineBy = JsonCodec.GetString(pdfCfg, "combine_by", string.Empty);
                string combineNameTpl = JsonCodec.GetString(pdfCfg, "combine_name", "{Document}_{YYYY-MM-DD}");

                if (!combineOnly)
                {
                    foreach (var item in selected)
                    {
                        if (item.View is ViewSchedule) continue;
                        string sub = ExpandFolder(item, folderBy, "PDF", now, missingTokens, translit, sanitize);
                        string stem = ExpandTemplate(item, namingTpl, "PDF", now, missingTokens, translit, sanitize);
                        string dir = string.IsNullOrEmpty(sub) ? outDir : Path.Combine(outDir, sub);
                        string dest = reserver.ReserveUniqueWithReason(dir, stem, ".pdf", out PathRenameReason renameReason);
                        if (renameReason == PathRenameReason.InRunCollision)
                            AddWarn(warnings, "renamed", $"Renamed '{item.View.Name}' to '{Path.GetFileName(dest)}' to avoid a file name collision.");
                        else if (renameReason == PathRenameReason.ExistingFile)
                            plannedExistingConflictRenames++;

                        plannedFiles.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                        {
                            ["format"] = "pdf",
                            ["path"] = dest,
                            ["view_id"] = item.View.Id.Value,
                            ["paper"] = item.PaperLabel
                        });
                        pdfJobs.Add((item, dest, Path.GetFileNameWithoutExtension(dest), renameReason == PathRenameReason.ExistingFile));
                    }
                }

                if (combine || combineOnly || !string.IsNullOrWhiteSpace(combineBy))
                {
                    var groupOrder = new List<string>();
                    var groups = new Dictionary<string, List<CandidateItem>>(StringComparer.OrdinalIgnoreCase);
                    foreach (var item in selected)
                    {
                        if (item.View is ViewSchedule) continue;
                        string gk = string.IsNullOrWhiteSpace(combineBy)
                            ? "__ALL__"
                            : (ResolveTokenValue(item, combineBy, "PDF", now, out _) ?? "Other");
                        if (string.IsNullOrWhiteSpace(gk)) gk = "Other";
                        if (!groups.ContainsKey(gk))
                        {
                            groups[gk] = new List<CandidateItem>();
                            groupOrder.Add(gk);
                        }
                        groups[gk].Add(item);
                    }

                    foreach (var gk in groupOrder)
                    {
                        var byDoc = groups[gk].GroupBy(c => c.SourceDoc).First();
                        var ids = byDoc.Select(c => c.View.Id).ToList();
                        string sub = ExpandGlobalFolder(folderBy, doc, "PDF", now, translit, sanitize);
                        string stem = FileNaming.SanitizeFileName(
                            ExpandGlobalTokens(combineNameTpl, doc, now) + (gk == "__ALL__" ? string.Empty : "_" + gk),
                            translit, sanitize);
                        string dir = string.IsNullOrEmpty(sub) ? outDir : Path.Combine(outDir, sub);
                        string dest = reserver.ReserveUniqueWithReason(dir, stem, ".pdf", out PathRenameReason renameReason);
                        if (renameReason == PathRenameReason.InRunCollision)
                        {
                            string groupLabel = gk == "__ALL__" ? (doc.Title ?? stem) : gk;
                            AddWarn(warnings, "renamed", $"Renamed combined PDF '{groupLabel}' to '{Path.GetFileName(dest)}' to avoid a file name collision.");
                        }
                        else if (renameReason == PathRenameReason.ExistingFile)
                        {
                            plannedExistingConflictRenames++;
                        }

                        plannedFiles.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                        {
                            ["format"] = "pdf_combined",
                            ["path"] = dest,
                            ["pages"] = ids.Count
                        });
                        pdfCombineJobs.Add((byDoc.Key, ids, byDoc.First().Sheet != null, dest, Path.GetFileNameWithoutExtension(dest), renameReason == PathRenameReason.ExistingFile));
                    }
                }
            }

            // 2. Plan DWG export
            if (dwgOn && selected.Count > 0)
            {
                foreach (var item in selected)
                {
                    if (item.View is ViewSchedule) continue;
                    string sub = ExpandFolder(item, folderBy, "DWG", now, missingTokens, translit, sanitize);
                    string stem = ExpandTemplate(item, namingTpl, "DWG", now, missingTokens, translit, sanitize);
                    string dir = string.IsNullOrEmpty(sub) ? outDir : Path.Combine(outDir, sub);
                    string dest = reserver.ReserveUniqueWithReason(dir, stem, ".dwg", out PathRenameReason renameReason);
                    if (renameReason == PathRenameReason.InRunCollision)
                        AddWarn(warnings, "renamed", $"Renamed '{item.View.Name}' to '{Path.GetFileName(dest)}' to avoid a file name collision.");
                    else if (renameReason == PathRenameReason.ExistingFile)
                        plannedExistingConflictRenames++;

                    plannedFiles.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                    {
                        ["format"] = "dwg",
                        ["path"] = dest,
                        ["view_id"] = item.View.Id.Value
                    });
                    dwgJobs.Add((item, dest, renameReason == PathRenameReason.ExistingFile));
                }
            }

            // 3. Plan Images (PNG/JPG/TIFF)
            string imgFmt = imgOn ? (JsonCodec.GetString(imgCfg, "format", "png") ?? "png").Trim().ToLowerInvariant() : "png";
            int imgWidthPx = imgOn ? JsonCodec.GetInt(imgCfg, "width_px", 3840) : 3840;
            int imgDpi = imgOn ? JsonCodec.GetInt(imgCfg, "dpi", 300) : 300;
            if (imgOn && selected.Count > 0)
            {
                string ext = imgFmt == "jpeg" ? "jpg" : (imgFmt == "tiff" ? "tif" : imgFmt);
                foreach (var item in selected)
                {
                    if (item.View is ViewSchedule) continue;
                    string sub = ExpandFolder(item, folderBy, ext.ToUpperInvariant(), now, missingTokens, translit, sanitize);
                    string stem = ExpandTemplate(item, namingTpl, ext.ToUpperInvariant(), now, missingTokens, translit, sanitize);
                    string dir = string.IsNullOrEmpty(sub) ? outDir : Path.Combine(outDir, sub);
                    string dest = reserver.ReserveUniqueWithReason(dir, stem, "." + ext, out PathRenameReason renameReason);
                    if (renameReason == PathRenameReason.InRunCollision)
                        AddWarn(warnings, "renamed", $"Renamed '{item.View.Name}' to '{Path.GetFileName(dest)}' to avoid a file name collision.");
                    else if (renameReason == PathRenameReason.ExistingFile)
                        plannedExistingConflictRenames++;

                    plannedFiles.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                    {
                        ["format"] = ext,
                        ["path"] = dest,
                        ["view_id"] = item.View.Id.Value
                    });
                    imgJobs.Add((item, dest, ext, renameReason == PathRenameReason.ExistingFile));
                }
            }

            // 4. Plan Model-level IFC export
            if (ifcOn)
            {
                if (JsonCodec.GetBool(ifcCfg, "store_ifc_guid", false))
                {
                    AddWarn(warnings, "ifc_option",
                        "The 'store_ifc_guid' option is no longer supported because bimplot never changes the model; StoreIFCGUID was forced to false.");
                }

                string fileStem = JsonCodec.GetString(ifcCfg, "file_name", "{Document}_{YYYY-MM-DD}");
                string sub = ExpandGlobalFolder(folderBy, doc, "IFC", now, translit, sanitize);
                string stem = FileNaming.SanitizeFileName(ExpandGlobalTokens(fileStem, doc, now), translit, sanitize);
                string dir = string.IsNullOrEmpty(sub) ? outDir : Path.Combine(outDir, sub);
                string dest = reserver.ReserveUniqueWithReason(dir, stem, ".ifc", out PathRenameReason renameReason);
                if (renameReason == PathRenameReason.InRunCollision)
                    AddWarn(warnings, "renamed", $"Renamed IFC model '{doc.Title ?? stem}' to '{Path.GetFileName(dest)}' to avoid a file name collision.");
                else if (renameReason == PathRenameReason.ExistingFile)
                    plannedExistingConflictRenames++;

                plannedFiles.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                {
                    ["format"] = "ifc",
                    ["path"] = dest
                });
                ifcJob = (true, dest, Path.GetFileNameWithoutExtension(dest), renameReason == PathRenameReason.ExistingFile);
            }

            // Phase 2: Execute exports
            bool cancelled = false;
            if (dryRun)
            {
                existingConflictRenames = plannedExistingConflictRenames;
                if (IsCancelled(isCancelled))
                    cancelled = true;
            }
            else if (IsCancelled(isCancelled))
            {
                cancelled = true;
            }
            else
            {
                Directory.CreateDirectory(outDir);

                foreach (var job in pdfJobs)
                {
                    if (IsCancelled(isCancelled)) { cancelled = true; break; }
                    try
                    {
                        var opts = BuildPdfOptions(pdfCfg, job.Item.Sheet != null, false, job.FinalStem);
                        ExportCombinedPdf(job.Item.SourceDoc, new List<ElementId> { job.Item.View.Id }, opts, job.Dest);
                        exportedFiles.Add(MakeEntry("pdf", job.Dest, job.Item));
                        if (job.RenamedForExisting) existingConflictRenames++;
                    }
                    catch (Exception ex)
                    {
                        AddWarn(warnings, "pdf_export", $"PDF failed for '{job.Item.View.Name}': {ex.Message}");
                    }
                }

                if (!cancelled)
                {
                    foreach (var job in pdfCombineJobs)
                    {
                        if (IsCancelled(isCancelled)) { cancelled = true; break; }
                        try
                        {
                            var opts = BuildPdfOptions(pdfCfg, job.IsSheet, true, job.FinalStem);
                            ExportCombinedPdf(job.SourceDoc, job.Ids, opts, job.Dest);
                            exportedFiles.Add(MakeModelEntry("pdf_combined", job.Dest, job.FinalStem));
                            if (job.RenamedForExisting) existingConflictRenames++;
                        }
                        catch (Exception ex)
                        {
                            AddWarn(warnings, "pdf_combine", $"Combined PDF failed: {ex.Message}");
                        }
                    }
                }

                if (!cancelled && dwgJobs.Count > 0)
                {
                    string setupName = JsonCodec.GetString(dwgCfg, "setup", string.Empty);
                    bool mergedViews = JsonCodec.GetBool(dwgCfg, "merged_views", true);
                    bool sharedCoords = JsonCodec.GetBool(dwgCfg, "shared_coords", true);
                    string acadVer = JsonCodec.GetString(dwgCfg, "version", "ACAD2018");
                    bool cleanupPcp = JsonCodec.GetBool(dwgCfg, "cleanup_pcp", true);

                    foreach (var job in dwgJobs)
                    {
                        if (IsCancelled(isCancelled)) { cancelled = true; break; }
                        try
                        {
                            var opts = BuildDwgOptions(job.Item.SourceDoc, setupName, mergedViews, sharedCoords, acadVer);
                            ExportSingleDwg(job.Item.SourceDoc, job.Item.View.Id, opts, job.Dest, cleanupPcp, renameOnConflict, reserver, warnings, job.Item.View.Name, auxiliaryFiles, ref existingConflictRenames);
                            exportedFiles.Add(MakeEntry("dwg", job.Dest, job.Item));
                            if (job.RenamedForExisting) existingConflictRenames++;
                        }
                        catch (Exception ex)
                        {
                            AddWarn(warnings, "dwg_export", $"DWG failed for '{job.Item.View.Name}': {ex.Message}");
                        }
                    }
                }

                if (!cancelled)
                {
                    foreach (var job in imgJobs)
                    {
                        if (IsCancelled(isCancelled)) { cancelled = true; break; }
                        try
                        {
                            ExportSingleImage(job.Item.SourceDoc, job.Item.View.Id, imgFmt, imgWidthPx, imgDpi, job.Dest);
                            exportedFiles.Add(MakeEntry(job.Ext, job.Dest, job.Item));
                            if (job.RenamedForExisting) existingConflictRenames++;
                        }
                        catch (Exception ex)
                        {
                            AddWarn(warnings, "image_export", $"Image failed for '{job.Item.View.Name}': {ex.Message}");
                        }
                    }
                }

                if (!cancelled && ifcJob.Enabled)
                {
                    if (IsCancelled(isCancelled))
                    {
                        cancelled = true;
                    }
                    else
                    {
                        try
                        {
                            ExportIfc(doc, ifcCfg, ifcJob.Dest);
                            exportedFiles.Add(MakeModelEntry("ifc", ifcJob.Dest, ifcJob.FinalStem));
                            if (ifcJob.RenamedForExisting) existingConflictRenames++;
                        }
                        catch (Exception ex)
                        {
                            AddWarn(warnings, "ifc_export", $"IFC export failed: {ex.Message}");
                        }
                    }
                }
            }

            // 5. Post-processing (optional ZIP) — never discard finished export results on ZIP failure
            string zipPath = null;
            if (!dryRun && !cancelled && exportedFiles.Count > 0 && JsonCodec.GetBool(postObj, "zip", false))
            {
                if (IsCancelled(isCancelled))
                {
                    cancelled = true;
                }
                else
                {
                    string candidateZip = FileNaming.ResolveZipPath(outDir, renameOnConflict, File.Exists, out bool zipRenamed);
                    try
                    {
                        var filesToZip = new List<string>();
                        foreach (var entry in exportedFiles)
                        {
                            if (entry is Dictionary<string, object> dict
                                && dict.TryGetValue("path", out var pObj)
                                && pObj is string pStr
                                && !string.IsNullOrEmpty(pStr))
                            {
                                filesToZip.Add(pStr);
                            }
                        }
                        filesToZip.AddRange(auxiliaryFiles);
                        FileNaming.CreateZipFromFiles(outDir, filesToZip, candidateZip);
                        zipPath = candidateZip;
                        if (zipRenamed)
                            existingConflictRenames++;
                    }
                    catch (Exception ex)
                    {
                        zipPath = null;
                        AddWarn(warnings, "zip_export", $"ZIP creation failed for '{candidateZip}': {ex.Message}");
                    }
                }
            }

            if (existingConflictRenames > 0)
            {
                string msg = existingConflictRenames == 1
                    ? "Added a suffix to 1 file because a file with the same name already existed."
                    : $"Added a suffix to {existingConflictRenames} files because files with the same names already existed.";
                AddWarn(warnings, "renamed", msg);
            }

            return new Dictionary<string, object>(StringComparer.Ordinal)
            {
                ["document"] = doc.Title ?? string.Empty,
                ["dry_run"] = dryRun,
                ["out_dir"] = outDir,
                ["selected_count"] = selected.Count,
                ["planned_count"] = plannedFiles.Count,
                ["exported_count"] = exportedFiles.Count,
                ["cancelled"] = cancelled,
                ["zip_path"] = zipPath,
                ["planned"] = plannedFiles,
                ["exported"] = exportedFiles,
                ["auxiliary_files"] = auxiliaryFiles
            };
        }

        private static bool IsCancelled(Func<bool> isCancelled) => isCancelled != null && isCancelled();

        private static PDFExportOptions BuildPdfOptions(Dictionary<string, object> cfg, bool isSheet, bool combine, string fileName)
        {
            var opts = new PDFExportOptions
            {
                Combine = combine,
                FileName = fileName,
                PaperFormat = ParsePaperFormat(JsonCodec.GetString(cfg, "paper_format", "default")),
                PaperOrientation = ParseOrientation(JsonCodec.GetString(cfg, "orientation", "auto")),
                PaperPlacement = string.Equals(JsonCodec.GetString(cfg, "placement", "center"), "offset", StringComparison.OrdinalIgnoreCase)
                    ? PaperPlacementType.LowerLeft
                    : PaperPlacementType.Center,
                HideCropBoundaries = JsonCodec.GetBool(cfg, "hide_crop", true),
                HideReferencePlane = JsonCodec.GetBool(cfg, "hide_ref_planes", true),
                HideScopeBoxes = JsonCodec.GetBool(cfg, "hide_scope_boxes", true),
                HideUnreferencedViewTags = JsonCodec.GetBool(cfg, "hide_unreferenced_tags", true),
                MaskCoincidentLines = JsonCodec.GetBool(cfg, "mask_coincident", false),
                AlwaysUseRaster = !JsonCodec.GetBool(cfg, "vector", true),
                StopOnError = false
            };

            string zoomMode = (JsonCodec.GetString(cfg, "zoom", isSheet ? "100" : "fit") ?? "100").Trim().ToLowerInvariant();
            if (zoomMode == "fit" || zoomMode == "fit_to_page")
            {
                opts.ZoomType = ZoomType.FitToPage;
            }
            else
            {
                opts.ZoomType = ZoomType.Zoom;
                opts.ZoomPercentage = JsonCodec.GetInt(cfg, "zoom_percent", 100);
            }

            string color = (JsonCodec.GetString(cfg, "color", "color") ?? "color").Trim().ToLowerInvariant();
            if (color == "grayscale" || color == "gray") opts.ColorDepth = ColorDepthType.GrayScale;
            else if (color == "bw" || color == "black_and_white" || color == "blackline") opts.ColorDepth = ColorDepthType.BlackLine;
            else opts.ColorDepth = ColorDepthType.Color;

            int dpi = JsonCodec.GetInt(cfg, "raster_dpi", 300);
            if (dpi >= 600) opts.RasterQuality = RasterQualityType.Presentation;
            else if (dpi >= 300) opts.RasterQuality = RasterQualityType.High;
            else if (dpi >= 150) opts.RasterQuality = RasterQualityType.Medium;
            else opts.RasterQuality = RasterQualityType.Low;

            return opts;
        }

        private static ExportPaperFormat ParsePaperFormat(string raw)
        {
            switch ((raw ?? "default").Trim().ToUpperInvariant())
            {
                case "A0": return ExportPaperFormat.ISO_A0;
                case "A1": return ExportPaperFormat.ISO_A1;
                case "A2": return ExportPaperFormat.ISO_A2;
                case "A3": return ExportPaperFormat.ISO_A3;
                case "A4": return ExportPaperFormat.ISO_A4;
                case "LETTER": return ExportPaperFormat.ANSI_A;
                case "TABLOID": return ExportPaperFormat.ANSI_B;
                default: return ExportPaperFormat.Default;
            }
        }

        private static PageOrientationType ParseOrientation(string raw)
        {
            switch ((raw ?? "auto").Trim().ToLowerInvariant())
            {
                case "landscape":
                case "land": return PageOrientationType.Landscape;
                case "portrait":
                case "port": return PageOrientationType.Portrait;
                default: return PageOrientationType.Auto;
            }
        }

        private static void ExportIfc(Document doc, Dictionary<string, object> cfg, string destPath)
        {
            string tempDir = CreateTempDir("ifc");
            try
            {
                int sb = JsonCodec.GetInt(cfg, "space_boundaries", 0);
                var opts = new IFCExportOptions
                {
                    SpaceBoundaryLevel = Math.Max(0, Math.Min(2, sb)),
                    WallAndColumnSplitting = JsonCodec.GetBool(cfg, "split_walls_by_level", false),
                    ExportBaseQuantities = JsonCodec.GetBool(cfg, "base_quantities", false)
                };

                string ver = (JsonCodec.GetString(cfg, "version", "IFC4RV") ?? "IFC4RV").Trim().ToUpperInvariant();
                if (ver == "IFC2X3" || ver == "IFC2X3CV2") opts.FileVersion = IFCVersion.IFC2x3CV2;
                else if (ver == "IFC4DTV") opts.FileVersion = IFCVersion.IFC4DTV;
                else opts.FileVersion = IFCVersion.IFC4RV;

                string viewName = JsonCodec.GetString(cfg, "view", string.Empty);
                if (!string.IsNullOrWhiteSpace(viewName))
                {
                    var v = new FilteredElementCollector(doc)
                        .OfClass(typeof(View))
                        .Cast<View>()
                        .FirstOrDefault(x => !x.IsTemplate && string.Equals(x.Name, viewName, StringComparison.OrdinalIgnoreCase));
                    if (v != null)
                        opts.FilterViewId = v.Id;
                }

                string classMap = JsonCodec.GetString(cfg, "class_mapping_file", string.Empty);
                if (!string.IsNullOrWhiteSpace(classMap) && File.Exists(classMap))
                    opts.FamilyMappingFile = classMap;

                string phaseName = JsonCodec.GetString(cfg, "phase", string.Empty);
                if (!string.IsNullOrWhiteSpace(phaseName))
                {
                    foreach (Phase ph in doc.Phases)
                    {
                        if (string.Equals(ph.Name, phaseName, StringComparison.OrdinalIgnoreCase))
                        {
                            opts.AddOption("ActivePhase", ph.Id.Value.ToString(CultureInfo.InvariantCulture));
                            break;
                        }
                    }
                }

                // Detail level (LOD): ExtraLow=0, Low=0.25, Medium=0.5, High=1
                string lod = (JsonCodec.GetString(cfg, "detail_level", "low") ?? "low").Trim().ToLowerInvariant();
                string lodVal = lod == "extra_low" ? "0" : (lod == "medium" || lod == "med" ? "0.5" : (lod == "high" ? "1" : "0.25"));
                opts.AddOption("TessellationLevelOfDetail", lodVal);

                // Coordinates (SitePlacement): 0=Shared, 1=Survey, 2=ProjectBasePoint, 3=Internal
                string coords = (JsonCodec.GetString(cfg, "coordinates", "shared") ?? "shared").Trim().ToLowerInvariant();
                string siteVal = coords == "survey" ? "1" : (coords == "pbp" || coords == "project_base" ? "2" : (coords == "internal" ? "3" : "0"));
                opts.AddOption("SitePlacement", siteVal);

                opts.AddOption("VisibleElementsOfCurrentView", JsonCodec.GetBool(cfg, "visible_only", true) ? "true" : "false");
                opts.AddOption("ExportRoomsInView", JsonCodec.GetBool(cfg, "export_rooms_in_3d", true) ? "true" : "false");
                opts.AddOption("Export2DElements", JsonCodec.GetBool(cfg, "export_2d_elements", true) ? "true" : "false");
                opts.AddOption("ExportIFCCommonPropertySets", JsonCodec.GetBool(cfg, "ifc_common_psets", true) ? "true" : "false");
                opts.AddOption("ExportInternalRevitPropertySets", JsonCodec.GetBool(cfg, "revit_psets", false) ? "true" : "false");
                opts.AddOption("ExportSchedulesAsPsets", JsonCodec.GetBool(cfg, "schedules_as_psets", false) ? "true" : "false");
                opts.AddOption("ExportMaterialPsets", JsonCodec.GetBool(cfg, "material_psets", false) ? "true" : "false");
                opts.AddOption("IncludeSiteElevation", JsonCodec.GetBool(cfg, "include_site_elevation", true) ? "true" : "false");

                opts.AddOption("StoreIFCGUID", "false");

                string userPsets = JsonCodec.GetString(cfg, "user_psets_file", string.Empty);
                if (!string.IsNullOrWhiteSpace(userPsets) && File.Exists(userPsets))
                {
                    opts.AddOption("ExportUserDefinedPsets", "true");
                    opts.AddOption("ExportUserDefinedPsetsFileName", userPsets);
                }

                string paramMap = JsonCodec.GetString(cfg, "param_mapping_file", string.Empty);
                if (!string.IsNullOrWhiteSpace(paramMap) && File.Exists(paramMap))
                {
                    opts.AddOption("ExportUserDefinedParameterMapping", "true");
                    opts.AddOption("ExportUserDefinedParameterMappingFileName", paramMap);
                }

                string ifcFileName = Path.GetFileName(destPath);
                if (string.IsNullOrWhiteSpace(ifcFileName)) ifcFileName = "out.ifc";
                using (var tx = new Transaction(doc, "bimplot: export IFC"))
                {
                    tx.Start();
                    try
                    {
                        doc.Export(tempDir, ifcFileName, opts);
                    }
                    finally
                    {
                        if (tx.HasStarted())
                            tx.RollBack();
                    }
                }

                string produced = Path.Combine(tempDir, ifcFileName);
                if (!File.Exists(produced))
                    produced = Directory.GetFiles(tempDir, "*.ifc").FirstOrDefault();
                if (string.IsNullOrEmpty(produced) || !File.Exists(produced))
                    throw new InvalidOperationException("Revit IFC export did not produce an .ifc file.");
                CopyToDest(produced, destPath);
            }
            finally
            {
                SafeDeleteDir(tempDir);
            }
        }

        private static void ExportCombinedPdf(Document doc, IList<ElementId> viewIds, PDFExportOptions opts, string destPath)
        {
            string tempDir = CreateTempDir("pdf");
            try
            {
                bool ok = doc.Export(tempDir, viewIds, opts);
                var produced = Directory.GetFiles(tempDir, "*.pdf")
                    .OrderByDescending(f => new FileInfo(f).Length)
                    .FirstOrDefault();
                if (!ok || string.IsNullOrEmpty(produced))
                    throw new InvalidOperationException("Revit PDF export did not produce a PDF.");
                CopyToDest(produced, destPath);
            }
            finally { SafeDeleteDir(tempDir); }
        }

        private static DWGExportOptions BuildDwgOptions(Document doc, string setupName, bool mergedViews, bool sharedCoords, string acadVer)
        {
            DWGExportOptions opts = null;
            if (!string.IsNullOrWhiteSpace(setupName))
            {
                try { opts = DWGExportOptions.GetPredefinedOptions(doc, setupName); }
                catch { opts = null; }
            }
            if (opts == null) opts = new DWGExportOptions();
            opts.MergedViews = mergedViews;
            opts.SharedCoords = sharedCoords;
            switch ((acadVer ?? "ACAD2018").Trim().ToUpperInvariant())
            {
                case "2013": case "ACAD2013": opts.FileVersion = ACADVersion.R2013; break;
                case "2010": case "ACAD2010": opts.FileVersion = ACADVersion.R2010; break;
                case "2007": case "ACAD2007": opts.FileVersion = ACADVersion.R2007; break;
                default: opts.FileVersion = ACADVersion.R2018; break;
            }
            return opts;
        }

        private static void ExportSingleDwg(
            Document doc,
            ElementId viewId,
            DWGExportOptions opts,
            string destPath,
            bool cleanupPcp,
            bool renameOnConflict,
            PathReserver reserver,
            List<Dictionary<string, object>> warnings,
            string viewName,
            List<string> auxiliaryFiles,
            ref int existingConflictRenames)
        {
            string tempDir = CreateTempDir("dwg");
            try
            {
                // Revit names the xrefs after the exported file and links them by name, so export
                // under the final name: the links stay valid and xrefs of different sheets cannot collide.
                string stem = Path.GetFileNameWithoutExtension(destPath);
                bool ok = doc.Export(tempDir, stem, new List<ElementId> { viewId }, opts);
                var dwgs = Directory.GetFiles(tempDir, "*.dwg").ToList();
                if (!ok || dwgs.Count == 0)
                    throw new InvalidOperationException("Revit DWG export did not produce a DWG.");
                string mainDwg = FileNaming.PickMainDwg(dwgs, stem);
                CopyToDest(mainDwg, destPath);

                if (!opts.MergedViews && dwgs.Count > 1)
                {
                    var destDir = Path.GetDirectoryName(destPath);
                    foreach (var xref in dwgs.Where(f => f != mainDwg))
                    {
                        string xrefName = Path.GetFileName(xref);
                        string xrefDest = Path.Combine(destDir, xrefName);
                        if (!reserver.TryReserveExact(xrefDest, out PathRenameReason conflict))
                        {
                            string detail = conflict == PathRenameReason.ExistingFile
                                ? $"a file named '{xrefName}' already exists"
                                : $"'{xrefName}' is already reserved by another file in this export";
                            AddWarn(warnings, "dwg_export",
                                $"Skipped DWG xref '{xrefName}' for '{viewName}' because {detail}.");
                            continue;
                        }
                        CopyToDest(xref, xrefDest);
                        auxiliaryFiles.Add(xrefDest);
                    }
                }
                // Images on the sheet (logos, planting, scans) stay separate files that the DWG links by
                // name. They cannot be renamed, and sheets of one model share them.
                foreach (var image in Directory.GetFiles(tempDir).Where(FileNaming.IsDwgLinkedImage))
                {
                    string imageName = Path.GetFileName(image);
                    string imageDest = Path.Combine(Path.GetDirectoryName(destPath), imageName);
                    if (reserver.TryReserveExact(imageDest))
                    {
                        CopyToDest(image, imageDest);
                        auxiliaryFiles.Add(imageDest);
                    }
                    else if (FileNaming.SameContent(image, imageDest))
                    {
                        auxiliaryFiles.Add(imageDest);
                    }
                    else
                    {
                        AddWarn(warnings, "dwg_export",
                            $"'{viewName}' links the image '{imageName}', but a different file with that name is already in the folder and was kept.");
                    }
                }
                if (!cleanupPcp)
                {
                    var destDir = Path.GetDirectoryName(destPath);
                    foreach (var pcp in Directory.GetFiles(tempDir, "*.pcp"))
                    {
                        string pcpName = Path.GetFileName(pcp);
                        if (renameOnConflict)
                        {
                            string pcpDest = reserver.ReserveUniqueWithReason(
                                destDir,
                                Path.GetFileNameWithoutExtension(pcpName),
                                Path.GetExtension(pcpName),
                                out PathRenameReason pcpReason);
                            if (pcpReason == PathRenameReason.ExistingFile)
                                existingConflictRenames++;
                            CopyToDest(pcp, pcpDest);
                            auxiliaryFiles.Add(pcpDest);
                        }
                        else
                        {
                            string pcpDest = Path.Combine(destDir, pcpName);
                            CopyToDest(pcp, pcpDest);
                            auxiliaryFiles.Add(pcpDest);
                        }
                    }
                }
            }
            finally { SafeDeleteDir(tempDir); }
        }

        private static void ExportSingleImage(Document doc, ElementId viewId, string imgFmt, int widthPx, int dpi, string destPath)
        {
            string tempDir = CreateTempDir("img");
            try
            {
                var fileType = imgFmt == "jpg" || imgFmt == "jpeg" ? ImageFileType.JPEGLossless
                    : (imgFmt == "tiff" || imgFmt == "tif" ? ImageFileType.TIFF : ImageFileType.PNG);
                var res = dpi >= 600 ? ImageResolution.DPI_600
                    : (dpi >= 300 ? ImageResolution.DPI_300
                    : (dpi >= 150 ? ImageResolution.DPI_150 : ImageResolution.DPI_72));

                var opts = new ImageExportOptions
                {
                    FilePath = Path.Combine(tempDir, "out"),
                    ExportRange = ExportRange.SetOfViews,
                    ZoomType = ZoomFitType.FitToPage,
                    FitDirection = FitDirectionType.Horizontal,
                    PixelSize = widthPx,
                    ImageResolution = res,
                    HLRandWFViewsFileType = fileType,
                    ShadowViewsFileType = fileType,
                    ShouldCreateWebSite = false
                };
                opts.SetViewsAndSheets(new List<ElementId> { viewId });
                doc.ExportImage(opts);

                var produced = Directory.GetFiles(tempDir)
                    .Where(f => f.EndsWith(".png", StringComparison.OrdinalIgnoreCase)
                             || f.EndsWith(".jpg", StringComparison.OrdinalIgnoreCase)
                             || f.EndsWith(".tif", StringComparison.OrdinalIgnoreCase))
                    .OrderByDescending(f => new FileInfo(f).Length)
                    .FirstOrDefault();
                if (string.IsNullOrEmpty(produced))
                    throw new InvalidOperationException("Revit ExportImage did not produce an image.");
                CopyToDest(produced, destPath);
            }
            finally { SafeDeleteDir(tempDir); }
        }

        private static List<CandidateItem> CollectCandidates(Document hostDoc, string kind, string viewSetName, HashSet<long> explicitIds, bool includeLinks)
        {
            var items = new List<CandidateItem>();
            CollectFromDoc(hostDoc, null, kind, viewSetName, explicitIds, items);
            if (includeLinks)
            {
                foreach (RevitLinkInstance link in new FilteredElementCollector(hostDoc).OfClass(typeof(RevitLinkInstance)))
                {
                    var ld = link.GetLinkDocument();
                    if (ld != null) CollectFromDoc(ld, ld.Title ?? link.Name, kind, viewSetName, explicitIds, items);
                }
            }
            return items;
        }

        private static void CollectFromDoc(Document doc, string linkName, string kind, string viewSetName, HashSet<long> explicitIds, List<CandidateItem> target)
        {
            HashSet<long> setIds = null;
            if (!string.IsNullOrWhiteSpace(viewSetName))
            {
                var vss = new FilteredElementCollector(doc).OfClass(typeof(ViewSheetSet)).Cast<ViewSheetSet>()
                    .FirstOrDefault(s => string.Equals(s.Name, viewSetName, StringComparison.OrdinalIgnoreCase));
                if (vss != null && vss.Views != null)
                {
                    setIds = new HashSet<long>();
                    foreach (View v in vss.Views) setIds.Add(v.Id.Value);
                }
            }

            Dictionary<long, FamilyInstance> titleBlocksBySheet =
                (kind == "sheets" || kind == "all") ? CollectTitleBlocksBySheet(doc) : null;

            foreach (View v in new FilteredElementCollector(doc).OfClass(typeof(View)).Cast<View>())
            {
                if (v == null || v.IsTemplate) continue;
                bool isSheet = v is ViewSheet;
                bool isSched = v is ViewSchedule;
                if (kind == "sheets" && !isSheet) continue;
                if (kind == "views" && (isSheet || isSched || !v.CanBePrinted)) continue;
                if (kind == "schedules" && !isSched) continue;
                if (setIds != null && !setIds.Contains(v.Id.Value)) continue;
                if (explicitIds.Count > 0 && !explicitIds.Contains(v.Id.Value)) continue;
                target.Add(BuildCandidate(doc, v, linkName, titleBlocksBySheet));
            }
        }

        /// <summary>
        /// Collects TitleBlock instances once at the document level using OwnerViewId.
        /// Avoids view-scoped FilteredElementCollector(doc, sheet.Id), which forces Revit
        /// to regenerate graphics (generating greps) for every sheet and its viewports.
        /// </summary>
        private static Dictionary<long, FamilyInstance> CollectTitleBlocksBySheet(Document doc)
        {
            var map = new Dictionary<long, FamilyInstance>();
            foreach (FamilyInstance tb in new FilteredElementCollector(doc)
                .OfCategory(BuiltInCategory.OST_TitleBlocks)
                .OfClass(typeof(FamilyInstance))
                .WhereElementIsNotElementType())
            {
                var ownerId = tb.OwnerViewId;
                if (ownerId != null && ownerId != ElementId.InvalidElementId)
                {
                    long key = ownerId.Value;
                    if (!map.ContainsKey(key))
                        map[key] = tb;
                }
            }
            return map;
        }

        private static CandidateItem BuildCandidate(
            Document doc,
            View view,
            string linkName,
            Dictionary<long, FamilyInstance> titleBlocksBySheet)
        {
            var cand = new CandidateItem
            {
                SourceDoc = doc,
                LinkName = linkName,
                View = view,
                PaperLabel = "Auto",
                Orientation = "Landscape"
            };
            if (view is ViewSheet sh)
            {
                FamilyInstance tb = null;
                if (titleBlocksBySheet != null)
                    titleBlocksBySheet.TryGetValue(sh.Id.Value, out tb);
                cand.TitleBlock = tb;
                if (tb != null)
                {
                    var wp = tb.get_Parameter(BuiltInParameter.SHEET_WIDTH);
                    var hp = tb.get_Parameter(BuiltInParameter.SHEET_HEIGHT);
                    if (wp != null && hp != null)
                    {
                        cand.WidthMm = UnitUtils.ConvertFromInternalUnits(wp.AsDouble(), UnitTypeId.Millimeters);
                        cand.HeightMm = UnitUtils.ConvertFromInternalUnits(hp.AsDouble(), UnitTypeId.Millimeters);
                        cand.Orientation = cand.HeightMm > cand.WidthMm ? "Portrait" : "Landscape";
                        cand.PaperLabel = ClassifyPaperSize(cand.WidthMm, cand.HeightMm);
                    }
                }
            }
            return cand;
        }

        private static string ClassifyPaperSize(double wMm, double hMm)
        {
            if (wMm <= 10 || hMm <= 10) return "Auto";
            double lo = Math.Min(wMm, hMm);
            double hi = Math.Max(wMm, hMm);
            bool Near(double a, double b) => Math.Abs(a - b) <= 12.0;
            if (Near(lo, 210) && Near(hi, 297)) return "A4";
            if (Near(lo, 297) && Near(hi, 420)) return "A3";
            if (Near(lo, 420) && Near(hi, 594)) return "A2";
            if (Near(lo, 594) && Near(hi, 841)) return "A1";
            if (Near(lo, 841) && Near(hi, 1189)) return "A0";
            if (Near(lo, 762) && Near(hi, 1067)) return "ARCH E1";
            if (Near(lo, 914) && Near(hi, 1219)) return "ARCH E";
            if (Near(lo, 610) && Near(hi, 914)) return "ARCH D";
            if (Near(lo, 457) && Near(hi, 610)) return "ARCH C";
            if (Near(lo, 279) && Near(hi, 432)) return "ANSI B";
            if (Near(lo, 216) && Near(hi, 279)) return "ANSI A";
            var gost = new[] { ("A4", 297.0, 210.0), ("A3", 420.0, 297.0), ("A2", 594.0, 420.0), ("A1", 841.0, 594.0) };
            foreach (var (name, shortSide, step) in gost)
            {
                if (Near(lo, shortSide))
                {
                    int mult = (int)Math.Round(hi / step);
                    if (mult >= 2 && mult <= 9 && Near(hi, mult * step))
                        return $"{name}x{mult}";
                }
            }
            return $"{Math.Round(wMm)}x{Math.Round(hMm)}mm";
        }

        private static string ExpandTemplate(CandidateItem item, string tpl, string fmt, DateTime now, HashSet<string> missing, bool translit, string sanitize)
        {
            string expanded = FileNaming.TokenRx.Replace(tpl ?? "{Number}_{Name}", m =>
            {
                string key = m.Groups[1].Value.Trim();
                string val = ResolveTokenValue(item, key, fmt, now, out bool found);
                if (!found) missing.Add(key);
                return val ?? string.Empty;
            });
            return FileNaming.SanitizeFileName(expanded, translit, sanitize);
        }

        private static string ExpandFolder(CandidateItem item, string folderBy, string fmt, DateTime now, HashSet<string> missing, bool translit, string sanitize)
        {
            if (string.IsNullOrWhiteSpace(folderBy)) return string.Empty;
            var parts = folderBy.Replace('\\', '/').Split(new[] { '/' }, StringSplitOptions.RemoveEmptyEntries);
            var clean = new List<string>();
            foreach (var p in parts)
            {
                string v = ExpandTemplate(item, p, fmt, now, missing, translit, sanitize);
                if (!string.IsNullOrWhiteSpace(v)) clean.Add(v);
            }
            return clean.Count > 0 ? Path.Combine(clean.ToArray()) : string.Empty;
        }

        private static string ExpandGlobalTokens(string tpl, Document doc, DateTime now)
        {
            return FileNaming.TokenRx.Replace(tpl ?? string.Empty, m =>
            {
                string key = m.Groups[1].Value.Trim();
                if (TryResolveGlobal(doc, key, string.Empty, now, out string v)) return v;
                if (doc?.ProjectInformation != null && TryReadElementParam(doc.ProjectInformation, key, out string pv)) return pv;
                return string.Empty;
            });
        }

        private static string ExpandGlobalFolder(string folderBy, Document doc, string fmt, DateTime now, bool translit, string sanitize)
        {
            if (string.IsNullOrWhiteSpace(folderBy)) return string.Empty;
            var parts = folderBy.Replace('\\', '/').Split(new[] { '/' }, StringSplitOptions.RemoveEmptyEntries);
            var clean = new List<string>();
            foreach (var p in parts)
            {
                string v = FileNaming.TokenRx.Replace(p, m =>
                {
                    string k = m.Groups[1].Value.Trim();
                    return TryResolveGlobal(doc, k, fmt, now, out string gv) ? gv : string.Empty;
                });
                v = FileNaming.SanitizeFileName(v, translit, sanitize);
                if (!string.IsNullOrWhiteSpace(v)) clean.Add(v);
            }
            return clean.Count > 0 ? Path.Combine(clean.ToArray()) : string.Empty;
        }

        private static bool TryResolveGlobal(Document doc, string key, string fmt, DateTime now, out string val)
        {
            switch (key.ToLowerInvariant())
            {
                case "yyyy-mm-dd": case "date": val = now.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture); return true;
                case "yyyy": val = now.ToString("yyyy", CultureInfo.InvariantCulture); return true;
                case "mm": val = now.ToString("MM", CultureInfo.InvariantCulture); return true;
                case "dd": val = now.ToString("dd", CultureInfo.InvariantCulture); return true;
                case "format": val = fmt ?? string.Empty; return true;
                case "document": case "doc": val = doc?.Title ?? string.Empty; return true;
                case "project": case "project number": case "project_number": val = doc?.ProjectInformation?.Number ?? string.Empty; return true;
                case "project name": case "project_name": val = doc?.ProjectInformation?.Name ?? string.Empty; return true;
                default: val = null; return false;
            }
        }

        private static string ResolveTokenValue(CandidateItem item, string key, string fmt, DateTime now, out bool found)
        {
            if (TryResolveGlobal(item.SourceDoc, key, fmt, now, out string gv)) { found = true; return gv; }
            string k = key.Trim().ToLowerInvariant();
            var sh = item.Sheet;
            var v = item.View;
            switch (k)
            {
                case "number": case "sheet number": case "sheet_number":
                    found = true; return sh?.SheetNumber ?? v.Name ?? string.Empty;
                case "name": case "sheet name": case "sheet_name": case "view name":
                    found = true; return v.Name ?? string.Empty;
                case "section":
                    found = sh != null; return sh != null ? GuessSectionParam(sh) : string.Empty;
                case "rev": case "revision": case "current revision":
                    found = sh != null; return sh?.get_Parameter(BuiltInParameter.SHEET_CURRENT_REVISION)?.AsString() ?? string.Empty;
                case "paper": case "paper_format":
                    found = true; return item.PaperLabel;
            }
            if (TryReadElementParam(v, key, out string vv)) { found = true; return vv; }
            if (item.TitleBlock != null && TryReadElementParam(item.TitleBlock, key, out string tv)) { found = true; return tv; }
            found = false;
            return string.Empty;
        }

        private static bool TryReadElementParam(Element el, string name, out string val)
        {
            val = string.Empty;
            if (el == null || string.IsNullOrWhiteSpace(name)) return false;
            var p = el.LookupParameter(name);
            if (p == null) return false;
            if (p.StorageType == StorageType.String) val = p.AsString() ?? string.Empty;
            else val = p.AsValueString() ?? string.Empty;
            return true;
        }

        private static Dictionary<string, object> MakeEntry(string fmt, string path, CandidateItem item) =>
            new Dictionary<string, object>(StringComparer.Ordinal)
            {
                ["format"] = fmt,
                ["path"] = path,
                ["view"] = item.View.Name ?? string.Empty,
                ["bytes"] = File.Exists(path) ? new FileInfo(path).Length : 0L,
                ["sha256"] = ComputeSha256(path)
            };

        private static Dictionary<string, object> MakeModelEntry(string fmt, string path, string label) =>
            new Dictionary<string, object>(StringComparer.Ordinal)
            {
                ["format"] = fmt,
                ["path"] = path,
                ["view"] = label,
                ["bytes"] = File.Exists(path) ? new FileInfo(path).Length : 0L,
                ["sha256"] = ComputeSha256(path)
            };

        private static string ComputeSha256(string path)
        {
            if (!File.Exists(path)) return string.Empty;
            using (var sha = SHA256.Create())
            using (var fs = File.OpenRead(path))
                return BitConverter.ToString(sha.ComputeHash(fs)).Replace("-", string.Empty).ToLowerInvariant();
        }

        private static void AddWarn(List<Dictionary<string, object>> warnings, string source, string message) =>
            warnings.Add(new Dictionary<string, object>(StringComparer.Ordinal)
            {
                ["source"] = source,
                ["message"] = message
            });

        private static string CreateTempDir(string tag)
        {
            string d = Path.Combine(Path.GetTempPath(), $"bimplot_{tag}_{Guid.NewGuid():N}");
            Directory.CreateDirectory(d);
            return d;
        }

        private static void CopyToDest(string src, string dest)
        {
            string dir = Path.GetDirectoryName(dest);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            File.Copy(src, dest, overwrite: true);
        }

        private static void SafeDeleteDir(string dir)
        {
            try { if (Directory.Exists(dir)) Directory.Delete(dir, true); } catch { }
        }
    }
}
