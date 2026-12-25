use crate::pipe::ExportFailure;
use crate::presets::ScheduleSettings;
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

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
    pub exported_count: usize,
    pub failed_count: usize,
    pub files: Vec<String>,
    pub failures: Vec<ExportFailure>,
    #[serde(default)]
    pub notices: Vec<String>,
    pub zip_path: Option<String>,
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

fn assign_unique_stems<'a>(ordered: &[&'a ScheduleTable]) -> Vec<(&'a ScheduleTable, String)> {
    let mut used: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(ordered.len());
    for &t in ordered {
        let base = sanitize_name(&t.name);
        let stem = if used.insert(base.to_lowercase()) {
            base
        } else {
            let mut n = 2usize;
            loop {
                let cand = format!("{}_{}", base, n);
                if used.insert(cand.to_lowercase()) {
                    break cand;
                }
                n += 1;
            }
        };
        out.push((t, stem));
    }
    out
}

pub fn export_schedules(
    tables: &[ScheduleTable],
    formats: &[String],
    settings: &ScheduleSettings,
    out_dir: &Path,
    folder_by_format: bool,
    make_zip: bool,
) -> Result<ScheduleExportResult, String> {
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("Failed creating '{}': {}", out_dir.display(), e))?;

    let mut ordered: Vec<&ScheduleTable> = tables.iter().collect();
    ordered.sort_by_key(|t| t.id);
    let stemmed = assign_unique_stems(&ordered);

    let mut written: Vec<String> = Vec::new();
    let mut failures: Vec<ExportFailure> = Vec::new();
    let has = |f: &str| formats.iter().any(|x| x.eq_ignore_ascii_case(f));

    // 1. Native XLSX via rust_xlsxwriter (zero Excel required!)
    if has("xlsx") && !ordered.is_empty() {
        let dir = if folder_by_format {
            out_dir.join("XLSX")
        } else {
            out_dir.to_path_buf()
        };
        if let Err(e) = fs::create_dir_all(&dir) {
            failures.push(ExportFailure {
                format: "xlsx".to_string(),
                message: format!("Failed creating '{}': {}", dir.display(), e),
            });
        } else if settings.single_workbook {
            let dest = dir.join("schedules.xlsx");
            match write_xlsx_workbook(&ordered, settings, &dest) {
                Ok(()) => written.push(dest.to_string_lossy().to_string()),
                Err(e) => failures.push(ExportFailure {
                    format: "xlsx".to_string(),
                    message: e,
                }),
            }
        } else {
            for (t, stem) in &stemmed {
                let dest = dir.join(format!("{}.xlsx", stem));
                match write_xlsx_workbook(&[*t], settings, &dest) {
                    Ok(()) => written.push(dest.to_string_lossy().to_string()),
                    Err(e) => failures.push(ExportFailure {
                        format: "xlsx".to_string(),
                        message: format!("'{}': {}", t.name, e),
                    }),
                }
            }
        }
    }

    // 2. CSV (RFC 4180 + configurable delimiter + UTF-8 BOM / UTF-8 / Windows-1251)
    if has("csv") {
        let dir = if folder_by_format {
            out_dir.join("CSV")
        } else {
            out_dir.to_path_buf()
        };
        if let Err(e) = fs::create_dir_all(&dir) {
            failures.push(ExportFailure {
                format: "csv".to_string(),
                message: format!("Failed creating '{}': {}", dir.display(), e),
            });
        } else {
            let delim = if settings.delimiter == "\\t"
                || settings.delimiter.eq_ignore_ascii_case("tab")
            {
                "\t"
            } else if settings.delimiter.is_empty() {
                ";"
            } else {
                settings.delimiter.as_str()
            };
            for (t, stem) in &stemmed {
                let text = render_delimited(t, delim, settings, true);
                let dest = dir.join(format!("{}.csv", stem));
                match write_encoded_text(&dest, &text, &settings.encoding) {
                    Ok(()) => written.push(dest.to_string_lossy().to_string()),
                    Err(e) => failures.push(ExportFailure {
                        format: "csv".to_string(),
                        message: format!("'{}': {}", t.name, e),
                    }),
                }
            }
        }
    }

    // 3. TXT (clean tab-separated plain text)
    if has("txt") {
        let dir = if folder_by_format {
            out_dir.join("TXT")
        } else {
            out_dir.to_path_buf()
        };
        if let Err(e) = fs::create_dir_all(&dir) {
            failures.push(ExportFailure {
                format: "txt".to_string(),
                message: format!("Failed creating '{}': {}", dir.display(), e),
            });
        } else {
            for (t, stem) in &stemmed {
                let text = render_delimited(t, "\t", settings, false);
                let dest = dir.join(format!("{}.txt", stem));
                match write_encoded_text(&dest, &text, &settings.encoding) {
                    Ok(()) => written.push(dest.to_string_lossy().to_string()),
                    Err(e) => failures.push(ExportFailure {
                        format: "txt".to_string(),
                        message: format!("'{}': {}", t.name, e),
                    }),
                }
            }
        }
    }

    // 4. Markdown (.md — GitHub Flavored Markdown table)
    if has("md") {
        let dir = if folder_by_format {
            out_dir.join("MD")
        } else {
            out_dir.to_path_buf()
        };
        if let Err(e) = fs::create_dir_all(&dir) {
            failures.push(ExportFailure {
                format: "md".to_string(),
                message: format!("Failed creating '{}': {}", dir.display(), e),
            });
        } else {
            for (t, stem) in &stemmed {
                let md = render_markdown(t, settings);
                let dest = dir.join(format!("{}.md", stem));
                match fs::write(&dest, md) {
                    Ok(()) => written.push(dest.to_string_lossy().to_string()),
                    Err(e) => failures.push(ExportFailure {
                        format: "md".to_string(),
                        message: format!("'{}': Failed writing '{}': {}", t.name, dest.display(), e),
                    }),
                }
            }
        }
    }

    let zip_path = if make_zip && !written.is_empty() {
        let zp = PathBuf::from(format!(
            "{}.zip",
            out_dir.to_string_lossy().trim_end_matches(['\\', '/'])
        ));
        match zip_files(out_dir, &written, &zp) {
            Ok(()) => Some(zp.to_string_lossy().to_string()),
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

    let exported_count = written.len();
    let failed_count = failures.len();

    Ok(ScheduleExportResult {
        out_dir: out_dir.to_string_lossy().to_string(),
        exported_count,
        failed_count,
        files: written,
        failures,
        notices: Vec::new(),
        zip_path,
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

fn zip_files(root: &Path, files: &[String], dest_zip: &Path) -> Result<(), String> {
    let f = File::create(dest_zip).map_err(|e| e.to_string())?;
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for fp in files {
        let p = Path::new(fp);
        let rel = p.strip_prefix(root).unwrap_or(p);
        let name = rel.to_string_lossy().replace('\\', "/");
        zw.start_file(name, opts).map_err(|e| e.to_string())?;
        let data = fs::read(p).map_err(|e| e.to_string())?;
        zw.write_all(&data).map_err(|e| e.to_string())?;
    }
    zw.finish().map_err(|e| e.to_string())?;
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
        let res = export_schedules(&tables, &fmts, &settings, &tmp, true, true).unwrap();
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
            .map(|z| Path::new(z).exists())
            .unwrap_or(false));
        let _ = fs::remove_dir_all(&tmp);
        if let Some(z) = res.zip_path {
            let _ = fs::remove_file(z);
        }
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
        let res = export_schedules(&tables, &fmts, &settings, &tmp, false, false).unwrap();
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
        let res = export_schedules(&tables, &fmts, &settings, &tmp, false, false).unwrap();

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
        let res = export_schedules(&tables, &["xlsx".into()], &settings, &tmp, false, false).unwrap();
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
        let res = export_schedules(&tables, &["xlsx".into()], &settings, &tmp, false, false).unwrap();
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
}
