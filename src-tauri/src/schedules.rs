use crate::pipe::{ExportFailure, OnConflict};
use crate::presets::ScheduleSettings;
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleCatalogItem {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleTable {
    pub id: i64,
    pub name: String,
    pub title: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub totals: Vec<String>,
    #[serde(default)]
    pub column_kinds: Vec<String>,
    #[serde(default)]
    pub decimal_symbol: Option<String>,
    #[serde(default)]
    pub digit_grouping_symbol: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleExportResult {
    pub out_dir: String,
    pub planned_count: usize,
    pub exported_count: usize,
    pub failed_count: usize,
    pub files: Vec<String>,
    pub failures: Vec<ExportFailure>,
    #[serde(default)]
    pub notices: Vec<String>,
    pub zip_path: Option<String>,
    pub cancelled: bool,
    #[serde(skip)]
    pub replaced_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScheduleFileKind {
    XlsxSingleWorkbook,
    XlsxTable(usize),
    Csv(usize),
    Txt(usize),
    Md(usize),
}

#[derive(Debug, Clone)]
pub struct PlannedScheduleFile {
    pub format: &'static str,
    pub path: PathBuf,
    pub schedule_id: Option<i64>,
    pub renamed_due_to_disk: bool,
    kind: ScheduleFileKind,
}

#[derive(Debug, Clone)]
pub struct ScheduleExportPlan {
    pub files: Vec<PlannedScheduleFile>,
    pub zip_path: Option<PathBuf>,
    pub zip_renamed_due_to_disk: bool,
    pub renamed_existing_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
enum ExcelCellValue {
    Text,
    Number {
        value: f64,
        decimal_places: usize,
        use_grouping: bool,
    },
}

fn path_key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").to_lowercase()
}

fn zip_stem_for_dir(out_dir: &Path) -> String {
    let trimmed = out_dir.to_string_lossy();
    let trimmed = trimmed.trim_end_matches(['\\', '/']);
    Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("export")
        .to_string()
}

pub fn default_zip_path(out_dir: &Path) -> PathBuf {
    out_dir.join(format!("{}.zip", zip_stem_for_dir(out_dir)))
}

pub fn resolve_zip_path(out_dir: &Path, on_conflict: OnConflict) -> (PathBuf, bool) {
    let base = default_zip_path(out_dir);
    if on_conflict == OnConflict::Replace || !base.exists() {
        return (base, false);
    }
    let stem = zip_stem_for_dir(out_dir);
    let mut n = 2usize;
    loop {
        let cand = out_dir.join(format!("{}_{}.zip", stem, n));
        if !cand.exists() {
            return (cand, true);
        }
        n += 1;
    }
}

struct SchedulePathReserver {
    used_replace: HashSet<String>,
    used_actual: HashSet<String>,
}

impl SchedulePathReserver {
    fn new() -> Self {
        Self {
            used_replace: HashSet::new(),
            used_actual: HashSet::new(),
        }
    }

    fn reserve(
        &mut self,
        dir: &Path,
        base_stem: &str,
        ext: &str,
        on_conflict: OnConflict,
    ) -> (PathBuf, bool) {
        let replace_path = {
            let mut n = 1usize;
            loop {
                let name = if n == 1 {
                    format!("{}.{}", base_stem, ext)
                } else {
                    format!("{}_{}.{}", base_stem, n, ext)
                };
                let cand = dir.join(name);
                if self.used_replace.insert(path_key(&cand)) {
                    break cand;
                }
                n += 1;
            }
        };

        if on_conflict == OnConflict::Replace {
            return (replace_path, false);
        }

        let actual_path = {
            let mut n = 1usize;
            loop {
                let name = if n == 1 {
                    format!("{}.{}", base_stem, ext)
                } else {
                    format!("{}_{}.{}", base_stem, n, ext)
                };
                let cand = dir.join(name);
                let key = path_key(&cand);
                if !self.used_actual.contains(&key) && !cand.exists() {
                    self.used_actual.insert(key);
                    break cand;
                }
                n += 1;
            }
        };

        let renamed_due_to_disk = path_key(&actual_path) != path_key(&replace_path);
        (actual_path, renamed_due_to_disk)
    }
}

/// Shared planner used by both conflict checking and actual export so the two cannot disagree.
pub fn plan_schedule_exports(
    items: &[ScheduleCatalogItem],
    formats: &[String],
    settings: &ScheduleSettings,
    out_dir: &Path,
    folder_by_format: bool,
    make_zip: bool,
    on_conflict: OnConflict,
) -> ScheduleExportPlan {
    let mut ordered: Vec<&ScheduleCatalogItem> = items.iter().collect();
    ordered.sort_by_key(|t| t.id);

    let mut reserver = SchedulePathReserver::new();
    let mut files = Vec::new();
    let mut renamed_existing_count = 0usize;
    let has = |f: &str| formats.iter().any(|x| x.eq_ignore_ascii_case(f));

    if has("xlsx") && !ordered.is_empty() {
        let dir = if folder_by_format {
            out_dir.join("XLSX")
        } else {
            out_dir.to_path_buf()
        };
        if settings.single_workbook {
            let (path, renamed) = reserver.reserve(&dir, "schedules", "xlsx", on_conflict);
            if renamed {
                renamed_existing_count += 1;
            }
            files.push(PlannedScheduleFile {
                format: "xlsx",
                path,
                schedule_id: None,
                renamed_due_to_disk: renamed,
                kind: ScheduleFileKind::XlsxSingleWorkbook,
            });
        } else {
            for (idx, item) in ordered.iter().enumerate() {
                let base = sanitize_name(&item.name);
                let (path, renamed) = reserver.reserve(&dir, &base, "xlsx", on_conflict);
                if renamed {
                    renamed_existing_count += 1;
                }
                files.push(PlannedScheduleFile {
                    format: "xlsx",
                    path,
                    schedule_id: Some(item.id),
                    renamed_due_to_disk: renamed,
                    kind: ScheduleFileKind::XlsxTable(idx),
                });
            }
        }
    }

    if has("csv") {
        let dir = if folder_by_format {
            out_dir.join("CSV")
        } else {
            out_dir.to_path_buf()
        };
        for (idx, item) in ordered.iter().enumerate() {
            let base = sanitize_name(&item.name);
            let (path, renamed) = reserver.reserve(&dir, &base, "csv", on_conflict);
            if renamed {
                renamed_existing_count += 1;
            }
            files.push(PlannedScheduleFile {
                format: "csv",
                path,
                schedule_id: Some(item.id),
                renamed_due_to_disk: renamed,
                kind: ScheduleFileKind::Csv(idx),
            });
        }
    }

    if has("txt") {
        let dir = if folder_by_format {
            out_dir.join("TXT")
        } else {
            out_dir.to_path_buf()
        };
        for (idx, item) in ordered.iter().enumerate() {
            let base = sanitize_name(&item.name);
            let (path, renamed) = reserver.reserve(&dir, &base, "txt", on_conflict);
            if renamed {
                renamed_existing_count += 1;
            }
            files.push(PlannedScheduleFile {
                format: "txt",
                path,
                schedule_id: Some(item.id),
                renamed_due_to_disk: renamed,
                kind: ScheduleFileKind::Txt(idx),
            });
        }
    }

    if has("md") {
        let dir = if folder_by_format {
            out_dir.join("MD")
        } else {
            out_dir.to_path_buf()
        };
        for (idx, item) in ordered.iter().enumerate() {
            let base = sanitize_name(&item.name);
            let (path, renamed) = reserver.reserve(&dir, &base, "md", on_conflict);
            if renamed {
                renamed_existing_count += 1;
            }
            files.push(PlannedScheduleFile {
                format: "md",
                path,
                schedule_id: Some(item.id),
                renamed_due_to_disk: renamed,
                kind: ScheduleFileKind::Md(idx),
            });
        }
    }

    let (zip_path, zip_renamed_due_to_disk) = if make_zip && !files.is_empty() {
        let (zp, renamed) = resolve_zip_path(out_dir, on_conflict);
        if renamed {
            renamed_existing_count += 1;
        }
        (Some(zp), renamed)
    } else {
        (None, false)
    };

    ScheduleExportPlan {
        files,
        zip_path,
        zip_renamed_due_to_disk,
        renamed_existing_count,
    }
}

/// Checks which planned schedule files (including the ZIP archive) already exist on disk.
pub fn check_schedule_conflicts(
    items: &[ScheduleCatalogItem],
    formats: &[String],
    settings: &ScheduleSettings,
    out_dir: &Path,
    folder_by_format: bool,
    make_zip: bool,
) -> (Vec<String>, usize) {
    let plan = plan_schedule_exports(
        items,
        formats,
        settings,
        out_dir,
        folder_by_format,
        make_zip,
        OnConflict::Replace,
    );
    let planned_count = plan.files.len();
    let mut existing = Vec::new();
    for file in &plan.files {
        if file.path.exists() {
            existing.push(file.path.to_string_lossy().to_string());
        }
    }
    if let Some(zp) = &plan.zip_path {
        if zp.exists() {
            existing.push(zp.to_string_lossy().to_string());
        }
    }
    (existing, planned_count)
}

pub fn cancelled_schedule_export_result(out_dir: &Path) -> ScheduleExportResult {
    ScheduleExportResult {
        out_dir: out_dir.to_string_lossy().to_string(),
        planned_count: 0,
        exported_count: 0,
        failed_count: 0,
        files: Vec::new(),
        failures: Vec::new(),
        notices: Vec::new(),
        zip_path: None,
        cancelled: true,
        replaced_count: 0,
    }
}

fn is_cancelled(flag: Option<&AtomicBool>) -> bool {
    flag.map(|f| f.load(Ordering::SeqCst)).unwrap_or(false)
}

pub fn format_renamed_existing_notice(count: usize) -> String {
    let noun = if count == 1 { "file" } else { "files" };
    format!(
        "Kept existing files: added a number suffix to {} new {}.",
        count, noun
    )
}

#[allow(clippy::too_many_arguments)]
pub fn export_schedules(
    tables: &[ScheduleTable],
    formats: &[String],
    settings: &ScheduleSettings,
    out_dir: &Path,
    folder_by_format: bool,
    make_zip: bool,
    on_conflict: OnConflict,
    cancel_flag: Option<&AtomicBool>,
) -> Result<ScheduleExportResult, String> {
    let mut ordered: Vec<&ScheduleTable> = tables.iter().collect();
    ordered.sort_by_key(|t| t.id);

    let catalog_items: Vec<ScheduleCatalogItem> = ordered
        .iter()
        .map(|t| ScheduleCatalogItem {
            id: t.id,
            name: t.name.clone(),
        })
        .collect();

    let plan = plan_schedule_exports(
        &catalog_items,
        formats,
        settings,
        out_dir,
        folder_by_format,
        make_zip,
        on_conflict,
    );
    let planned_count = plan.files.len();

    if is_cancelled(cancel_flag) {
        return Ok(ScheduleExportResult {
            out_dir: out_dir.to_string_lossy().to_string(),
            planned_count,
            exported_count: 0,
            failed_count: 0,
            files: Vec::new(),
            failures: Vec::new(),
            notices: Vec::new(),
            zip_path: None,
            cancelled: true,
            replaced_count: 0,
        });
    }

    fs::create_dir_all(out_dir)
        .map_err(|e| format!("Failed creating '{}': {}", out_dir.display(), e))?;

    let delim = if settings.delimiter == "\\t" || settings.delimiter.eq_ignore_ascii_case("tab") {
        "\t"
    } else if settings.delimiter.is_empty() {
        ";"
    } else {
        settings.delimiter.as_str()
    };

    let mut written: Vec<String> = Vec::new();
    let mut failures: Vec<ExportFailure> = Vec::new();
    let mut notices: Vec<String> = Vec::new();
    let mut failed_dirs: HashSet<String> = HashSet::new();
    let mut replaced_count = 0usize;
    let mut renamed_written_count = 0usize;
    let mut cancelled = false;

    for job in &plan.files {
        if is_cancelled(cancel_flag) {
            cancelled = true;
            break;
        }

        if let Some(parent) = job.path.parent() {
            let pkey = path_key(parent);
            if failed_dirs.contains(&pkey) {
                continue;
            }
            if let Err(e) = fs::create_dir_all(parent) {
                failed_dirs.insert(pkey);
                failures.push(ExportFailure {
                    format: job.format.to_string(),
                    message: format!("Failed creating '{}': {}", parent.display(), e),
                });
                continue;
            }
        }

        let existed_before = job.path.exists();
        let write_res = match job.kind {
            ScheduleFileKind::XlsxSingleWorkbook => {
                write_xlsx_workbook(&ordered, settings, &job.path)
            }
            ScheduleFileKind::XlsxTable(idx) => {
                let t = ordered[idx];
                write_xlsx_workbook(&[t], settings, &job.path)
                    .map_err(|e| format!("'{}': {}", t.name, e))
            }
            ScheduleFileKind::Csv(idx) => {
                let t = ordered[idx];
                let text = render_delimited(t, delim, settings, true);
                write_encoded_text(&job.path, &text, &settings.encoding)
                    .map_err(|e| format!("'{}': {}", t.name, e))
            }
            ScheduleFileKind::Txt(idx) => {
                let t = ordered[idx];
                let text = render_delimited(t, "\t", settings, false);
                write_encoded_text(&job.path, &text, &settings.encoding)
                    .map_err(|e| format!("'{}': {}", t.name, e))
            }
            ScheduleFileKind::Md(idx) => {
                let t = ordered[idx];
                let md = render_markdown(t, settings);
                fs::write(&job.path, md).map_err(|e| {
                    format!("'{}': Failed writing '{}': {}", t.name, job.path.display(), e)
                })
            }
        };

        match write_res {
            Ok(()) => {
                written.push(job.path.to_string_lossy().to_string());
                if on_conflict == OnConflict::Replace && existed_before {
                    replaced_count += 1;
                }
                if job.renamed_due_to_disk {
                    renamed_written_count += 1;
                }
            }
            Err(e) => failures.push(ExportFailure {
                format: job.format.to_string(),
                message: e,
            }),
        }
    }

    // A cancel that arrives after the last file only matters if the ZIP is still to come.
    if !cancelled && make_zip && !written.is_empty() && is_cancelled(cancel_flag) {
        cancelled = true;
    }

    let zip_path = if !cancelled && make_zip && !written.is_empty() {
        let zp = plan
            .zip_path
            .clone()
            .unwrap_or_else(|| resolve_zip_path(out_dir, on_conflict).0);
        let existed_before = zp.exists();
        match zip_files(out_dir, &written, &zp) {
            Ok(()) => {
                if on_conflict == OnConflict::Replace && existed_before {
                    replaced_count += 1;
                }
                if plan.zip_renamed_due_to_disk {
                    renamed_written_count += 1;
                }
                Some(zp.to_string_lossy().to_string())
            }
            Err(e) => {
                failures.push(ExportFailure {
                    format: "zip".to_string(),
                    message: format!("Failed creating '{}': {}", zp.display(), e),
                });
                None
            }
        }
    } else {
        None
    };

    if on_conflict == OnConflict::Rename && renamed_written_count > 0 {
        notices.push(format_renamed_existing_notice(renamed_written_count));
    }

    let exported_count = written.len();
    let failed_count = failures.len();

    Ok(ScheduleExportResult {
        out_dir: out_dir.to_string_lossy().to_string(),
        planned_count,
        exported_count,
        failed_count,
        files: written,
        failures,
        notices,
        zip_path,
        cancelled,
        replaced_count,
    })
}

fn excel_num_format(use_grouping: bool, decimal_places: usize) -> Option<String> {
    if !use_grouping && decimal_places == 0 {
        return None;
    }
    let int_fmt = if use_grouping { "#,##0" } else { "0" };
    if decimal_places == 0 {
        Some(int_fmt.to_string())
    } else {
        Some(format!("{}.{}", int_fmt, "0".repeat(decimal_places)))
    }
}

fn classify_excel_cell(
    raw: &str,
    col_kind: Option<&str>,
    decimal_symbol: Option<&str>,
    digit_grouping_symbol: Option<&str>,
) -> ExcelCellValue {
    match col_kind.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("text") => ExcelCellValue::Text,
        Some("number") => parse_typed_number(raw, decimal_symbol, digit_grouping_symbol),
        _ => parse_untyped_lossless_number(raw),
    }
}

fn parse_typed_number(
    raw: &str,
    decimal_symbol: Option<&str>,
    digit_grouping_symbol: Option<&str>,
) -> ExcelCellValue {
    let s = raw.trim();
    if s.is_empty() {
        return ExcelCellValue::Text;
    }
    let (negative, body) = if let Some(rest) = s.strip_prefix('-') {
        (true, rest)
    } else {
        (false, s)
    };
    if body.is_empty() {
        return ExcelCellValue::Text;
    }

    let dec = decimal_symbol.filter(|d| !d.is_empty()).unwrap_or(".");
    let grp = digit_grouping_symbol.filter(|g| !g.is_empty() && *g != dec);

    let (int_part, frac_part) = if let Some(idx) = body.find(dec) {
        let int_p = &body[..idx];
        let frac_p = &body[idx + dec.len()..];
        if frac_p.is_empty()
            || frac_p.contains(dec)
            || !frac_p.chars().all(|c| c.is_ascii_digit())
        {
            return ExcelCellValue::Text;
        }
        (int_p, Some(frac_p))
    } else {
        (body, None)
    };

    if int_part.is_empty() {
        return ExcelCellValue::Text;
    }

    let (int_digits, use_grouping) = if int_part.chars().all(|c| c.is_ascii_digit()) {
        (int_part.to_string(), false)
    } else if let Some(g) = grp {
        let groups: Vec<&str> =
            if g.chars().all(|c| c == ' ' || c == '\u{00A0}' || c == '\u{202F}') {
                int_part.split([' ', '\u{00A0}', '\u{202F}']).collect()
            } else {
                int_part.split(g).collect()
            };
        if groups.len() < 2 {
            return ExcelCellValue::Text;
        }
        let first = groups[0];
        if !(1..=3).contains(&first.len()) || !first.chars().all(|c| c.is_ascii_digit()) {
            return ExcelCellValue::Text;
        }
        for &part in &groups[1..] {
            if part.len() != 3 || !part.chars().all(|c| c.is_ascii_digit()) {
                return ExcelCellValue::Text;
            }
        }
        (groups.concat(), true)
    } else {
        return ExcelCellValue::Text;
    };

    if int_digits.len() > 1 && int_digits.starts_with('0') {
        return ExcelCellValue::Text;
    }

    let frac_trimmed = frac_part.map(|f| f.trim_end_matches('0')).unwrap_or("");
    let mut sig_buf = String::with_capacity(int_digits.len() + frac_trimmed.len());
    sig_buf.push_str(&int_digits);
    sig_buf.push_str(frac_trimmed);
    let sig = sig_buf.trim_start_matches('0');
    if sig.len() > 15 {
        return ExcelCellValue::Text;
    }
    if negative && sig.is_empty() {
        return ExcelCellValue::Text;
    }

    let mut norm = String::with_capacity(int_digits.len() + frac_part.map_or(0, |f| f.len() + 1) + 1);
    if negative {
        norm.push('-');
    }
    norm.push_str(&int_digits);
    let decimal_places = if let Some(f) = frac_part {
        norm.push('.');
        norm.push_str(f);
        f.len()
    } else {
        0
    };

    match norm.parse::<f64>() {
        Ok(value) if value.is_finite() => ExcelCellValue::Number {
            value,
            decimal_places,
            use_grouping,
        },
        _ => ExcelCellValue::Text,
    }
}

fn parse_untyped_lossless_number(raw: &str) -> ExcelCellValue {
    if raw.is_empty() {
        return ExcelCellValue::Text;
    }
    let (negative, body) = if let Some(rest) = raw.strip_prefix('-') {
        (true, rest)
    } else {
        (false, raw)
    };
    if body.is_empty() {
        return ExcelCellValue::Text;
    }

    let mut sep_pos: Option<(usize, char)> = None;
    for (idx, ch) in body.char_indices() {
        if ch.is_ascii_digit() {
            continue;
        }
        if (ch == '.' || ch == ',') && sep_pos.is_none() {
            sep_pos = Some((idx, ch));
            continue;
        }
        return ExcelCellValue::Text;
    }

    let (int_part, frac_part) = match sep_pos {
        Some((idx, sep)) => {
            let int_p = &body[..idx];
            let frac_p = &body[idx + 1..];
            if int_p.is_empty() || frac_p.is_empty() {
                return ExcelCellValue::Text;
            }
            if sep == ',' && frac_p.len() == 3 {
                return ExcelCellValue::Text;
            }
            if frac_p.ends_with('0') {
                return ExcelCellValue::Text;
            }
            (int_p, Some(frac_p))
        }
        None => (body, None),
    };

    if int_part.len() > 1 && int_part.starts_with('0') {
        return ExcelCellValue::Text;
    }

    let mut all_digits = String::with_capacity(int_part.len() + frac_part.map_or(0, str::len));
    all_digits.push_str(int_part);
    if let Some(f) = frac_part {
        all_digits.push_str(f);
    }
    let sig = all_digits.trim_start_matches('0');
    if sig.len() > 15 {
        return ExcelCellValue::Text;
    }
    if negative && sig.is_empty() {
        return ExcelCellValue::Text;
    }

    let mut norm = String::with_capacity(raw.len());
    if negative {
        norm.push('-');
    }
    norm.push_str(int_part);
    if let Some(f) = frac_part {
        norm.push('.');
        norm.push_str(f);
    }

    match norm.parse::<f64>() {
        Ok(value) if value.is_finite() => ExcelCellValue::Number {
            value,
            decimal_places: 0,
            use_grouping: false,
        },
        _ => ExcelCellValue::Text,
    }
}

fn write_xlsx_workbook(
    tables: &[&ScheduleTable],
    settings: &ScheduleSettings,
    dest: &Path,
) -> Result<(), String> {
    let mut wb = Workbook::new();
    let title_fmt = Format::new().set_bold().set_font_size(12);
    let hdr_fmt = Format::new().set_bold().set_background_color(0xF2F2F2);
    let total_fmt = Format::new().set_bold();
    let mut num_formats: HashMap<(bool, usize), Format> = HashMap::new();

    let mut used_names = HashSet::new();
    for t in tables {
        let sheet_name = unique_excel_sheet_name(&t.name, &mut used_names);
        let ws = wb.add_worksheet();
        ws.set_name(&sheet_name).map_err(|e| e.to_string())?;

        let mut row_idx: u32 = 0;
        let mut col_widths: Vec<usize> = Vec::new();
        let mut track_width = |col: usize, text: &str| {
            if col >= col_widths.len() {
                col_widths.resize(col + 1, 8);
            }
            let len = text.chars().count().min(60);
            if len + 3 > col_widths[col] {
                col_widths[col] = len + 3;
            }
        };

        if settings.include_title && !t.title.is_empty() {
            ws.write_string_with_format(row_idx, 0, &t.title, &title_fmt)
                .map_err(|e| e.to_string())?;
            row_idx += 1;
        }

        if settings.include_headers && !t.headers.is_empty() {
            for (c, h) in t.headers.iter().enumerate() {
                ws.write_string_with_format(row_idx, c as u16, h, &hdr_fmt)
                    .map_err(|e| e.to_string())?;
                track_width(c, h);
            }
            ws.set_freeze_panes(row_idx + 1, 0)
                .map_err(|e| e.to_string())?;
            row_idx += 1;
        }

        for r in &t.rows {
            for (c, val) in r.iter().enumerate() {
                let col_kind = t.column_kinds.get(c).map(String::as_str);
                match classify_excel_cell(
                    val,
                    col_kind,
                    t.decimal_symbol.as_deref(),
                    t.digit_grouping_symbol.as_deref(),
                ) {
                    ExcelCellValue::Number {
                        value,
                        decimal_places,
                        use_grouping,
                    } => {
                        if let Some(fmt_str) = excel_num_format(use_grouping, decimal_places) {
                            let fmt = num_formats
                                .entry((use_grouping, decimal_places))
                                .or_insert_with(|| Format::new().set_num_format(&fmt_str));
                            ws.write_number_with_format(row_idx, c as u16, value, fmt)
                                .map_err(|e| e.to_string())?;
                        } else {
                            ws.write_number(row_idx, c as u16, value)
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    ExcelCellValue::Text => {
                        ws.write_string(row_idx, c as u16, val)
                            .map_err(|e| e.to_string())?;
                    }
                }
                track_width(c, val);
            }
            row_idx += 1;
        }

        if settings.include_totals && !t.totals.is_empty() {
            for (c, val) in t.totals.iter().enumerate() {
                ws.write_string_with_format(row_idx, c as u16, val, &total_fmt)
                    .map_err(|e| e.to_string())?;
                track_width(c, val);
            }
        }

        for (c, w) in col_widths.iter().enumerate() {
            let _ = ws.set_column_width(c as u16, *w as f64);
        }
    }

    wb.save(dest)
        .map_err(|e| format!("Failed writing XLSX '{}': {}", dest.display(), e))
}

fn render_delimited(t: &ScheduleTable, delim: &str, settings: &ScheduleSettings, quote: bool) -> String {
    let mut lines = Vec::new();
    let esc = |s: &str| -> String {
        if !quote {
            return s.replace(['\r', '\n', '\t'], " ");
        }
        if s.contains(delim) || s.contains('"') || s.contains('\n') || s.contains('\r') {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    };

    if settings.include_title && !t.title.is_empty() {
        lines.push(esc(&t.title));
    }
    if settings.include_headers && !t.headers.is_empty() {
        lines.push(t.headers.iter().map(|s| esc(s)).collect::<Vec<_>>().join(delim));
    }
    for r in &t.rows {
        lines.push(r.iter().map(|s| esc(s)).collect::<Vec<_>>().join(delim));
    }
    if settings.include_totals && !t.totals.is_empty() {
        lines.push(t.totals.iter().map(|s| esc(s)).collect::<Vec<_>>().join(delim));
    }
    lines.join("\r\n") + "\r\n"
}

fn render_markdown(t: &ScheduleTable, settings: &ScheduleSettings) -> String {
    let mut out = String::new();
    let esc = |s: &str| s.replace('|', "\\|").replace(['\r', '\n'], " ");
    if settings.include_title && !t.title.is_empty() {
        out.push_str(&format!("# {}\n\n", t.title));
    }
    let col_count = t
        .headers
        .len()
        .max(t.rows.iter().map(|r| r.len()).max().unwrap_or(0))
        .max(1);
    let headers: Vec<String> = if settings.include_headers && !t.headers.is_empty() {
        (0..col_count)
            .map(|i| esc(t.headers.get(i).map(String::as_str).unwrap_or("")))
            .collect()
    } else {
        (1..=col_count).map(|i| format!("Col {}", i)).collect()
    };
    out.push_str(&format!("| {} |\n", headers.join(" | ")));
    out.push_str(&format!("| {} |\n", vec!["---"; col_count].join(" | ")));
    for r in &t.rows {
        let cells: Vec<String> = (0..col_count)
            .map(|i| esc(r.get(i).map(String::as_str).unwrap_or("")))
            .collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    if settings.include_totals && !t.totals.is_empty() {
        let cells: Vec<String> = (0..col_count)
            .map(|i| {
                let s = esc(t.totals.get(i).map(String::as_str).unwrap_or(""));
                if s.is_empty() {
                    s
                } else {
                    format!("**{}**", s)
                }
            })
            .collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    out
}

fn write_encoded_text(path: &Path, text: &str, encoding: &str) -> Result<(), String> {
    let mut f =
        File::create(path).map_err(|e| format!("Failed creating '{}': {}", path.display(), e))?;
    match encoding.to_ascii_lowercase().as_str() {
        "utf8" => f.write_all(text.as_bytes()).map_err(|e| e.to_string()),
        "cp1251" | "windows-1251" => {
            let bytes = encode_cp1251(text);
            f.write_all(&bytes).map_err(|e| e.to_string())
        }
        _ => {
            // utf8-bom default (opens Cyrillic cleanly in Microsoft Excel!)
            f.write_all(&[0xEF, 0xBB, 0xBF]).map_err(|e| e.to_string())?;
            f.write_all(text.as_bytes()).map_err(|e| e.to_string())
        }
    }
}

/// Zero-dependency Cyrillic Windows-1251 encoder for legacy Excel CSV compatibility.
fn encode_cp1251(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let cp = ch as u32;
        if cp < 0x80 {
            out.push(cp as u8);
        } else if (0x0410..=0x044F).contains(&cp) {
            out.push((cp - 0x0410 + 0xC0) as u8);
        } else {
            let b = match ch {
                'Ё' => 0xA8,
                'ё' => 0xB8,
                '№' => 0xB9,
                '«' => 0xAB,
                '»' => 0xBB,
                '–' => 0x96,
                '—' => 0x97,
                '°' => 0xB0,
                '±' => 0xB1,
                _ => b'?',
            };
            out.push(b);
        }
    }
    out
}

fn sanitize_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_whitespace()
        {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let clean = out.trim_matches(['_', '.', ' ']);
    if clean.is_empty() {
        "schedule".into()
    } else {
        clean.into()
    }
}

fn clean_excel_sheet_fragment(raw: &str, max_chars: usize) -> String {
    let filtered: String = raw
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':') && !c.is_control())
        .collect();
    let trimmed = filtered.trim().trim_matches('\'').trim();
    let truncated: String = trimmed.chars().take(max_chars).collect();
    let final_clean = truncated.trim().trim_matches('\'').trim();
    if final_clean.is_empty() {
        "Sheet".to_string()
    } else if final_clean.eq_ignore_ascii_case("history") {
        "History_1".to_string()
    } else {
        final_clean.to_string()
    }
}

fn unique_excel_sheet_name(raw: &str, used: &mut HashSet<String>) -> String {
    let base = clean_excel_sheet_fragment(raw, 31);
    if used.insert(base.to_lowercase()) {
        return base;
    }
    let mut i = 2usize;
    loop {
        let suffix = format!("_{}", i);
        let max_prefix = 31usize.saturating_sub(suffix.len());
        let prefix = clean_excel_sheet_fragment(&base, max_prefix);
        let cand = format!("{}{}", prefix, suffix);
        if used.insert(cand.to_lowercase()) {
            return cand;
        }
        i += 1;
    }
}

fn relative_zip_entry_name(root: &Path, file: &Path) -> String {
    if let Ok(rel) = file.strip_prefix(root) {
        let s = rel.to_string_lossy().replace('\\', "/");
        if !s.is_empty() {
            return s;
        }
    }

    let root_norm = root
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_string();
    let file_norm = file.to_string_lossy().replace('/', "\\");
    if !root_norm.is_empty() && file_norm.len() > root_norm.len() {
        let prefix = &file_norm[..root_norm.len()];
        let rest = &file_norm[root_norm.len()..];
        if prefix.eq_ignore_ascii_case(&root_norm) && rest.starts_with('\\') {
            let trimmed = rest.trim_start_matches('\\').replace('\\', "/");
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }

    file.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string())
}

pub fn zip_files(root: &Path, files: &[String], dest_zip: &Path) -> Result<(), String> {
    if let Some(parent) = dest_zip.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }

    static ZIP_TMP_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    let seq = ZIP_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = dest_zip
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("export.zip");
    let tmp_zip = dest_zip
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{}.{}.{}.tmp", fname, std::process::id(), seq));

    let dest_key = path_key(dest_zip);
    let write_res = (|| -> Result<(), String> {
        let f = File::create(&tmp_zip).map_err(|e| e.to_string())?;
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut seen_entries: HashSet<String> = HashSet::new();

        for fp in files {
            let p = Path::new(fp);
            if path_key(p) == dest_key {
                continue;
            }
            let name = relative_zip_entry_name(root, p);
            if !seen_entries.insert(name.to_lowercase()) {
                continue;
            }
            zw.start_file(name, opts).map_err(|e| e.to_string())?;
            let mut src = File::open(p).map_err(|e| e.to_string())?;
            std::io::copy(&mut src, &mut zw).map_err(|e| e.to_string())?;
        }
        zw.finish().map_err(|e| e.to_string())?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_zip);
        return Err(err);
    }

    if let Err(e) = fs::rename(&tmp_zip, dest_zip) {
        let _ = fs::remove_file(&tmp_zip);
        return Err(e.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SCHED_TEST_SEQ: AtomicUsize = AtomicUsize::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bimplot_sched_{}_{}_{}",
            label,
            std::process::id(),
            SCHED_TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read_zip_entry(zip_path: &Path, entry: &str) -> String {
        let f = File::open(zip_path).unwrap();
        let mut archive = zip::ZipArchive::new(f).unwrap();
        let mut item = archive.by_name(entry).unwrap();
        let mut buf = String::new();
        item.read_to_string(&mut buf).unwrap();
        buf
    }

    fn sample_table(id: i64, name: &str) -> ScheduleTable {
        ScheduleTable {
            id,
            name: name.into(),
            title: name.into(),
            headers: vec!["Col".into()],
            rows: vec![vec![format!("row-{}", id)]],
            totals: Vec::new(),
            column_kinds: Vec::new(),
            decimal_symbol: None,
            digit_grouping_symbol: None,
        }
    }

    #[test]
    fn exports_xlsx_csv_txt_md_and_zip() {
        let tmp = temp_dir("basic");
        let tables = vec![ScheduleTable {
            id: 1,
            name: "Экспликация помещений".into(),
            title: "Экспликация помещений (Этаж 1)".into(),
            headers: vec!["№".into(), "Помещение".into(), "Площадь, м²".into()],
            rows: vec![
                vec!["101".into(), "Лобби".into(), "84.5".into()],
                vec!["102".into(), "Колясочная".into(), "22.0".into()],
            ],
            totals: vec!["".into(), "Итого".into(), "106.5".into()],
            column_kinds: Vec::new(),
            decimal_symbol: None,
            digit_grouping_symbol: None,
        }];
        let fmts = vec!["xlsx".into(), "csv".into(), "txt".into(), "md".into()];
        let settings = ScheduleSettings::default();
        let res = export_schedules(
            &tables,
            &fmts,
            &settings,
            &tmp,
            true,
            true,
            OnConflict::Replace,
            None,
        )
        .unwrap();
        assert_eq!(res.exported_count, 4);
        assert_eq!(res.failed_count, 0);
        assert!(res.failures.is_empty());
        assert!(tmp.join("XLSX").join("schedules.xlsx").exists());
        let csv_bytes = fs::read(tmp.join("CSV").join("Экспликация_помещений.csv")).unwrap();
        assert_eq!(&csv_bytes[..3], &[0xEF, 0xBB, 0xBF]); // UTF-8 BOM
        let md = fs::read_to_string(tmp.join("MD").join("Экспликация_помещений.md")).unwrap();
        assert!(md.contains("| № | Помещение | Площадь, м² |"));
        assert!(md.contains("**106.5**"));
        assert!(res
            .zip_path
            .as_ref()
            .map(|z| {
                let zp = Path::new(z);
                zp.exists() && zp.parent() == Some(tmp.as_path())
            })
            .unwrap_or(false));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn deduplicates_colliding_schedule_filenames_by_ascending_id_case_insensitively() {
        let tmp = temp_dir("dedup");
        let tables = vec![
            sample_table(20, "Doors 1:2"),
            sample_table(10, "Doors 1/2"),
            sample_table(30, "DOORS"),
            sample_table(40, "doors"),
            sample_table(50, "Doors_1_2_2"),
        ];
        let fmts = vec!["csv".into()];
        let settings = ScheduleSettings::default();
        let res = export_schedules(
            &tables,
            &fmts,
            &settings,
            &tmp,
            false,
            false,
            OnConflict::Replace,
            None,
        )
        .unwrap();
        assert_eq!(res.exported_count, 5);
        assert_eq!(res.failed_count, 0);

        let f10 = fs::read_to_string(tmp.join("Doors_1_2.csv")).unwrap();
        let f20 = fs::read_to_string(tmp.join("Doors_1_2_2.csv")).unwrap();
        let f30 = fs::read_to_string(tmp.join("DOORS.csv")).unwrap();
        let f40 = fs::read_to_string(tmp.join("doors_2.csv")).unwrap();
        let f50 = fs::read_to_string(tmp.join("Doors_1_2_2_2.csv")).unwrap();
        assert!(f10.contains("row-10"));
        assert!(f20.contains("row-20"));
        assert!(f30.contains("row-30"));
        assert!(f40.contains("row-40"));
        assert!(f50.contains("row-50"));

        let on_disk = fs::read_dir(&tmp).unwrap().count();
        assert_eq!(on_disk, res.exported_count);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn failed_schedule_write_does_not_abort_remaining_tables() {
        let tmp = temp_dir("partial_fail");
        // Block writing "Blocked.csv" by creating a directory with that exact filename.
        fs::create_dir_all(tmp.join("Blocked.csv")).unwrap();

        let tables = vec![
            sample_table(1, "Alpha"),
            sample_table(2, "Blocked"),
            sample_table(3, "Gamma"),
        ];
        let fmts = vec!["csv".into()];
        let settings = ScheduleSettings::default();
        let res = export_schedules(
            &tables,
            &fmts,
            &settings,
            &tmp,
            false,
            false,
            OnConflict::Replace,
            None,
        )
        .unwrap();

        assert_eq!(res.exported_count, 2);
        assert_eq!(res.failed_count, 1);
        assert_eq!(res.failures.len(), 1);
        assert_eq!(res.failures[0].format, "csv");
        assert!(res.failures[0].message.contains("Blocked"));
        assert!(tmp.join("Alpha.csv").exists());
        assert!(tmp.join("Gamma.csv").exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn excel_sheet_names_strip_edge_apostrophes_and_stay_unique() {
        let mut used = HashSet::new();
        let n1 = unique_excel_sheet_name("'Doors'", &mut used);
        let n2 = unique_excel_sheet_name("Doors", &mut used);
        let n3 = unique_excel_sheet_name("DOORS", &mut used);
        let n4 = unique_excel_sheet_name("'''", &mut used);
        let n5 = unique_excel_sheet_name(&format!("{}'trailing", "A".repeat(30)), &mut used);

        assert_eq!(n1, "Doors");
        assert_eq!(n2, "Doors_2");
        assert_eq!(n3, "DOORS_3");
        assert_eq!(n4, "Sheet");
        assert!(!n5.starts_with('\''));
        assert!(!n5.ends_with('\''));
        assert!(n5.chars().count() <= 31);

        // Verify rust_xlsxwriter accepts all generated names in a real workbook
        let tmp = temp_dir("sheets");
        let tables = vec![
            sample_table(1, "'Doors'"),
            sample_table(2, "Doors"),
            sample_table(3, "'''"),
            sample_table(4, &format!("{}'X", "B".repeat(30))),
        ];
        let settings = ScheduleSettings {
            single_workbook: true,
            ..Default::default()
        };
        let res = export_schedules(
            &tables,
            &["xlsx".into()],
            &settings,
            &tmp,
            false,
            false,
            OnConflict::Replace,
            None,
        )
        .unwrap();
        assert_eq!(res.exported_count, 1);
        assert_eq!(res.failed_count, 0);
        let wb_xml = read_zip_entry(&tmp.join("schedules.xlsx"), "xl/workbook.xml");
        assert!(wb_xml.contains("name=\"Doors\""));
        assert!(wb_xml.contains("name=\"Doors_2\""));
        assert!(wb_xml.contains("name=\"Sheet\""));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn excel_cell_classification_preserves_values_with_and_without_column_kinds() {
        // Text column always stays text
        assert_eq!(
            classify_excel_cell("101", Some("text"), Some("."), Some(",")),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("22.0", Some("text"), Some("."), Some(",")),
            ExcelCellValue::Text
        );

        // Number column with US symbols (., ,)
        assert_eq!(
            classify_excel_cell("22.0", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Number {
                value: 22.0,
                decimal_places: 1,
                use_grouping: false
            }
        );
        assert_eq!(
            classify_excel_cell("1.10", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Number {
                value: 1.1,
                decimal_places: 2,
                use_grouping: false
            }
        );
        assert_eq!(
            classify_excel_cell("1,234", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Number {
                value: 1234.0,
                decimal_places: 0,
                use_grouping: true
            }
        );
        assert_eq!(
            classify_excel_cell("1,234.50", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Number {
                value: 1234.5,
                decimal_places: 2,
                use_grouping: true
            }
        );
        // Invalid grouping & unparseable values become text
        assert_eq!(
            classify_excel_cell("1,23", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("1234,567", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("12.5 m2", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("<varies>", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("-", Some("number"), Some("."), Some(",")),
            ExcelCellValue::Text
        );

        // Number column with RU symbols (decimal ',', grouping ' ')
        assert_eq!(
            classify_excel_cell("1 234,50", Some("number"), Some(","), Some(" ")),
            ExcelCellValue::Number {
                value: 1234.5,
                decimal_places: 2,
                use_grouping: true
            }
        );
        assert_eq!(
            classify_excel_cell("1\u{00A0}234,50", Some("number"), Some(","), Some(" ")),
            ExcelCellValue::Number {
                value: 1234.5,
                decimal_places: 2,
                use_grouping: true
            }
        );

        // Without column_kinds (older bridge): strict lossless rules
        assert_eq!(
            classify_excel_cell("1.10", None, None, None),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("22.0", None, None, None),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("1E3", None, None, None),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("1,234", None, None, None),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("+12.5", None, None, None),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("01", None, None, None),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("1 234", None, None, None),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("1234567890123456", None, None, None),
            ExcelCellValue::Text
        );
        assert_eq!(
            classify_excel_cell("123456789012345", None, None, None),
            ExcelCellValue::Number {
                value: 123456789012345.0,
                decimal_places: 0,
                use_grouping: false
            }
        );
        assert_eq!(
            classify_excel_cell("-84,5", None, None, None),
            ExcelCellValue::Number {
                value: -84.5,
                decimal_places: 0,
                use_grouping: false
            }
        );
        assert_eq!(
            classify_excel_cell("0", None, None, None),
            ExcelCellValue::Number {
                value: 0.0,
                decimal_places: 0,
                use_grouping: false
            }
        );
    }

    #[test]
    fn xlsx_writes_number_formats_for_typed_columns_and_preserves_text() {
        let tmp = temp_dir("xlsx_types");
        let tables = vec![ScheduleTable {
            id: 1,
            name: "Areas".into(),
            title: String::new(),
            headers: vec!["Code".into(), "Area".into(), "Cost".into()],
            rows: vec![
                vec!["1.10".into(), "22.0".into(), "1,234.50".into()],
                vec!["1E3".into(), "<varies>".into(), "-".into()],
            ],
            totals: Vec::new(),
            column_kinds: vec!["text".into(), "number".into(), "number".into()],
            decimal_symbol: Some(".".into()),
            digit_grouping_symbol: Some(",".into()),
        }];
        let settings = ScheduleSettings {
            include_title: false,
            ..Default::default()
        };
        let res = export_schedules(
            &tables,
            &["xlsx".into()],
            &settings,
            &tmp,
            false,
            false,
            OnConflict::Replace,
            None,
        )
        .unwrap();
        assert_eq!(res.exported_count, 1);
        assert_eq!(res.failed_count, 0);

        let xlsx = tmp.join("schedules.xlsx");
        let styles = read_zip_entry(&xlsx, "xl/styles.xml");
        let sheet = read_zip_entry(&xlsx, "xl/worksheets/sheet1.xml");
        let shared = read_zip_entry(&xlsx, "xl/sharedStrings.xml");

        // Text column values preserved verbatim in sharedStrings
        assert!(shared.contains(">1.10<"), "shared={shared}");
        assert!(shared.contains(">1E3<"), "shared={shared}");
        assert!(shared.contains("&lt;varies&gt;"), "shared={shared}");
        // Number formats preserve 22.0 and thousands separator + 2 decimals
        assert!(styles.contains("formatCode=\"0.0\""), "styles={styles}");
        assert!(styles.contains("formatCode=\"#,##0.00\""), "styles={styles}");
        // Numeric values written as numbers
        assert!(sheet.contains("<v>22</v>"), "sheet={sheet}");
        assert!(sheet.contains("<v>1234.5</v>"), "sheet={sheet}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rename_mode_keeps_existing_files_workbook_and_zip_intact_with_one_notice() {
        let tmp = temp_dir("rename_existing");
        let xlsx_dir = tmp.join("XLSX");
        let csv_dir = tmp.join("CSV");
        fs::create_dir_all(&xlsx_dir).unwrap();
        fs::create_dir_all(&csv_dir).unwrap();

        let old_xlsx = xlsx_dir.join("schedules.xlsx");
        let old_csv = csv_dir.join("Doors.csv");
        let old_csv_2 = csv_dir.join("Doors_2.csv");
        let old_zip = default_zip_path(&tmp);

        let xlsx_sentinel = b"OLD_XLSX_BYTES";
        let csv_sentinel = b"OLD_CSV_BYTES";
        let csv2_sentinel = b"OLD_CSV_2_BYTES";
        let zip_sentinel = b"OLD_ZIP_BYTES";
        fs::write(&old_xlsx, xlsx_sentinel).unwrap();
        fs::write(&old_csv, csv_sentinel).unwrap();
        fs::write(&old_csv_2, csv2_sentinel).unwrap();
        fs::write(&old_zip, zip_sentinel).unwrap();

        let tables = vec![sample_table(1, "Doors")];
        let fmts = vec!["xlsx".into(), "csv".into()];
        let settings = ScheduleSettings::default();

        let res = export_schedules(
            &tables,
            &fmts,
            &settings,
            &tmp,
            true,
            true,
            OnConflict::Rename,
            None,
        )
        .unwrap();

        assert!(!res.cancelled);
        assert_eq!(res.exported_count, 2);
        assert_eq!(res.failed_count, 0);
        // Existing files must keep their exact original bytes
        assert_eq!(fs::read(&old_xlsx).unwrap(), xlsx_sentinel);
        assert_eq!(fs::read(&old_csv).unwrap(), csv_sentinel);
        assert_eq!(fs::read(&old_csv_2).unwrap(), csv2_sentinel);
        assert_eq!(fs::read(&old_zip).unwrap(), zip_sentinel);

        // New files get first free suffix inside out_dir
        let new_xlsx = xlsx_dir.join("schedules_2.xlsx");
        let new_csv = csv_dir.join("Doors_3.csv");
        let new_zip = tmp.join(format!("{}_2.zip", zip_stem_for_dir(&tmp)));
        assert!(new_xlsx.exists());
        assert!(new_csv.exists());
        assert_eq!(
            res.zip_path.as_deref(),
            Some(new_zip.to_string_lossy().as_ref())
        );
        assert!(new_zip.exists());

        // Single notice with total files that got a suffix because of existing files (xlsx + csv + zip = 3)
        assert_eq!(res.notices.len(), 1);
        assert!(res.notices[0].contains("3"), "notice={}", res.notices[0]);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn conflict_check_matches_exact_files_written_by_export() {
        let tmp = temp_dir("conflict_match");
        let tables = vec![
            sample_table(20, "Doors 1:2"),
            sample_table(10, "Doors 1/2"),
            sample_table(30, "Rooms"),
        ];
        let catalog_items: Vec<ScheduleCatalogItem> = tables
            .iter()
            .map(|t| ScheduleCatalogItem {
                id: t.id,
                name: t.name.clone(),
            })
            .collect();
        let fmts = vec!["xlsx".into(), "csv".into(), "md".into()];
        let settings = ScheduleSettings::default();

        // Empty folder: no conflicts
        let (existing_empty, planned_empty) =
            check_schedule_conflicts(&catalog_items, &fmts, &settings, &tmp, true, true);
        assert!(existing_empty.is_empty());
        assert_eq!(planned_empty, 1 + 3 + 3); // 1 single workbook + 3 csv + 3 md

        // Export in replace mode
        let res = export_schedules(
            &tables,
            &fmts,
            &settings,
            &tmp,
            true,
            true,
            OnConflict::Replace,
            None,
        )
        .unwrap();
        assert_eq!(res.exported_count, planned_empty);

        // Conflict check must now report EVERY written file plus the ZIP
        let (existing_after, planned_after) =
            check_schedule_conflicts(&catalog_items, &fmts, &settings, &tmp, true, true);
        assert_eq!(planned_after, res.exported_count);

        let mut expected = res.files.clone();
        if let Some(ref zp) = res.zip_path {
            expected.push(zp.clone());
        }
        let expected_set: HashSet<String> = expected.iter().map(|p| path_key(Path::new(p))).collect();
        let actual_set: HashSet<String> = existing_after
            .iter()
            .map(|p| path_key(Path::new(p)))
            .collect();
        assert_eq!(actual_set, expected_set);

        let _ = fs::remove_dir_all(&tmp);
        if let Some(zp) = res.zip_path {
            let _ = fs::remove_file(zp);
        }
    }

    #[test]
    fn schedule_export_checks_cancel_flag_before_writing_and_skips_zip() {
        let tmp = temp_dir("cancel_sched");
        let tables = vec![sample_table(1, "Alpha"), sample_table(2, "Beta")];
        let fmts = vec!["csv".into(), "md".into()];
        let settings = ScheduleSettings::default();

        let flag = AtomicBool::new(true);
        let res = export_schedules(
            &tables,
            &fmts,
            &settings,
            &tmp,
            false,
            true,
            OnConflict::Replace,
            Some(&flag),
        )
        .unwrap();

        assert!(res.cancelled);
        assert_eq!(res.planned_count, 4);
        assert_eq!(res.exported_count, 0);
        assert_eq!(res.failed_count, 0);
        assert!(res.files.is_empty());
        assert!(res.zip_path.is_none());
        assert!(!default_zip_path(&tmp).exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn zip_files_creates_archive_inside_out_dir_with_only_listed_files() {
        let tmp = temp_dir("in_dir_zip");
        let pdf_dir = tmp.join("PDF");
        fs::create_dir_all(&pdf_dir).unwrap();
        let exported = pdf_dir.join("A-101.pdf");
        let unrelated = tmp.join("unrelated.txt");
        fs::write(&exported, b"pdf-content").unwrap();
        fs::write(&unrelated, b"should-not-be-zipped").unwrap();

        let zp = default_zip_path(&tmp);
        assert_eq!(zp.parent(), Some(tmp.as_path()));
        zip_files(
            &tmp,
            &[exported.to_string_lossy().to_string()],
            &zp,
        )
        .unwrap();
        assert!(zp.exists());

        let f = File::open(&zp).unwrap();
        let archive = zip::ZipArchive::new(f).unwrap();
        assert_eq!(archive.len(), 1);
        assert_eq!(read_zip_entry(&zp, "PDF/A-101.pdf"), "pdf-content");

        let _ = fs::remove_dir_all(&tmp);
    }
}
