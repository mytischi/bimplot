use crate::presets::ScheduleSettings;
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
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
}

#[derive(Debug, Clone, Serialize)]
pub struct ScheduleExportResult {
    pub out_dir: String,
    pub exported_count: usize,
    pub files: Vec<String>,
    pub zip_path: Option<String>,
}

pub fn export_schedules(
    tables: &[ScheduleTable],
    formats: &[String],
    settings: &ScheduleSettings,
    out_dir: &Path,
    folder_by_format: bool,
    make_zip: bool,
) -> Result<ScheduleExportResult, String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("Failed creating '{}': {}", out_dir.display(), e))?;

    let mut written: Vec<String> = Vec::new();
    let has = |f: &str| formats.iter().any(|x| x.eq_ignore_ascii_case(f));

    // 1. Native XLSX via rust_xlsxwriter (zero Excel required!)
    if has("xlsx") && !tables.is_empty() {
        let dir = if folder_by_format { out_dir.join("XLSX") } else { out_dir.to_path_buf() };
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

        if settings.single_workbook {
            let dest = dir.join("schedules.xlsx");
            write_xlsx_workbook(tables, settings, &dest)?;
            written.push(dest.to_string_lossy().to_string());
        } else {
            for t in tables {
                let dest = dir.join(format!("{}.xlsx", sanitize_name(&t.name)));
                write_xlsx_workbook(std::slice::from_ref(t), settings, &dest)?;
                written.push(dest.to_string_lossy().to_string());
            }
        }
    }

    // 2. CSV (RFC 4180 + configurable delimiter + UTF-8 BOM / UTF-8 / Windows-1251)
    if has("csv") {
        let dir = if folder_by_format { out_dir.join("CSV") } else { out_dir.to_path_buf() };
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let delim = if settings.delimiter == "\\t" || settings.delimiter.eq_ignore_ascii_case("tab") {
            "\t"
        } else if settings.delimiter.is_empty() {
            ";"
        } else {
            settings.delimiter.as_str()
        };
        for t in tables {
            let text = render_delimited(t, delim, settings, true);
            let dest = dir.join(format!("{}.csv", sanitize_name(&t.name)));
            write_encoded_text(&dest, &text, &settings.encoding)?;
            written.push(dest.to_string_lossy().to_string());
        }
    }

    // 3. TXT (clean tab-separated plain text)
    if has("txt") {
        let dir = if folder_by_format { out_dir.join("TXT") } else { out_dir.to_path_buf() };
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for t in tables {
            let text = render_delimited(t, "\t", settings, false);
            let dest = dir.join(format!("{}.txt", sanitize_name(&t.name)));
            write_encoded_text(&dest, &text, &settings.encoding)?;
            written.push(dest.to_string_lossy().to_string());
        }
    }

    // 4. Markdown (.md — GitHub Flavored Markdown table)
    if has("md") {
        let dir = if folder_by_format { out_dir.join("MD") } else { out_dir.to_path_buf() };
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for t in tables {
            let md = render_markdown(t, settings);
            let dest = dir.join(format!("{}.md", sanitize_name(&t.name)));
            fs::write(&dest, md).map_err(|e| format!("Failed writing '{}': {}", dest.display(), e))?;
            written.push(dest.to_string_lossy().to_string());
        }
    }

    let zip_path = if make_zip && !written.is_empty() {
        let zp = PathBuf::from(format!("{}.zip", out_dir.to_string_lossy().trim_end_matches(['\\', '/'])));
        zip_files(out_dir, &written, &zp)?;
        Some(zp.to_string_lossy().to_string())
    } else {
        None
    };

    Ok(ScheduleExportResult {
        out_dir: out_dir.to_string_lossy().to_string(),
        exported_count: written.len(),
        files: written,
        zip_path,
    })
}

fn write_xlsx_workbook(tables: &[ScheduleTable], settings: &ScheduleSettings, dest: &Path) -> Result<(), String> {
    let mut wb = Workbook::new();
    let title_fmt = Format::new().set_bold().set_font_size(12);
    let hdr_fmt = Format::new().set_bold().set_background_color(0xF2F2F2);
    let total_fmt = Format::new().set_bold();

    let mut used_names = std::collections::HashSet::new();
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
            ws.write_string_with_format(row_idx, 0, &t.title, &title_fmt).map_err(|e| e.to_string())?;
            row_idx += 1;
        }

        if settings.include_headers && !t.headers.is_empty() {
            for (c, h) in t.headers.iter().enumerate() {
                ws.write_string_with_format(row_idx, c as u16, h, &hdr_fmt).map_err(|e| e.to_string())?;
                track_width(c, h);
            }
            ws.set_freeze_panes(row_idx + 1, 0).map_err(|e| e.to_string())?;
            row_idx += 1;
        }

        for r in &t.rows {
            for (c, val) in r.iter().enumerate() {
                if let Ok(num) = val.replace(',', ".").parse::<f64>() {
                    if !val.starts_with('0') || val == "0" || val.starts_with("0.") || val.starts_with("0,") {
                        ws.write_number(row_idx, c as u16, num).map_err(|e| e.to_string())?;
                    } else {
                        ws.write_string(row_idx, c as u16, val).map_err(|e| e.to_string())?;
                    }
                } else {
                    ws.write_string(row_idx, c as u16, val).map_err(|e| e.to_string())?;
                }
                track_width(c, val);
            }
            row_idx += 1;
        }

        if settings.include_totals && !t.totals.is_empty() {
            for (c, val) in t.totals.iter().enumerate() {
                ws.write_string_with_format(row_idx, c as u16, val, &total_fmt).map_err(|e| e.to_string())?;
                track_width(c, val);
            }
        }

        for (c, w) in col_widths.iter().enumerate() {
            let _ = ws.set_column_width(c as u16, *w as f64);
        }
    }

    wb.save(dest).map_err(|e| format!("Failed writing XLSX '{}': {}", dest.display(), e))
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
        (0..col_count).map(|i| esc(t.headers.get(i).map(String::as_str).unwrap_or(""))).collect()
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
                if s.is_empty() { s } else { format!("**{}**", s) }
            })
            .collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    out
}

fn write_encoded_text(path: &Path, text: &str, encoding: &str) -> Result<(), String> {
    let mut f = File::create(path).map_err(|e| format!("Failed creating '{}': {}", path.display(), e))?;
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
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_whitespace() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let clean = out.trim_matches(['_', '.', ' ']);
    if clean.is_empty() { "schedule".into() } else { clean.into() }
}

fn unique_excel_sheet_name(raw: &str, used: &mut std::collections::HashSet<String>) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
        .take(28)
        .collect();
    let base = if cleaned.trim().is_empty() { "Sheet".to_string() } else { cleaned.trim().to_string() };
    let mut cand = base.clone();
    let mut i = 2;
    while !used.insert(cand.to_lowercase()) {
        cand = format!("{}_{}", base.chars().take(25).collect::<String>(), i);
        i += 1;
    }
    cand
}

fn zip_files(root: &Path, files: &[String], dest_zip: &Path) -> Result<(), String> {
    let f = File::create(dest_zip).map_err(|e| e.to_string())?;
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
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

    #[test]
    fn exports_xlsx_csv_txt_md_and_zip() {
        let tmp = std::env::temp_dir().join(format!("bimplot_sched_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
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
        }];
        let fmts = vec!["xlsx".into(), "csv".into(), "txt".into(), "md".into()];
        let settings = ScheduleSettings::default();
        let res = export_schedules(&tables, &fmts, &settings, &tmp, true, true).unwrap();
        assert_eq!(res.exported_count, 4);
        assert!(tmp.join("XLSX").join("schedules.xlsx").exists());
        let csv_bytes = fs::read(tmp.join("CSV").join("Экспликация_помещений.csv")).unwrap();
        assert_eq!(&csv_bytes[..3], &[0xEF, 0xBB, 0xBF]); // UTF-8 BOM
        let md = fs::read_to_string(tmp.join("MD").join("Экспликация_помещений.md")).unwrap();
        assert!(md.contains("| № | Помещение | Площадь, м² |"));
        assert!(md.contains("**106.5**"));
        assert!(res.zip_path.as_ref().map(|z| Path::new(z).exists()).unwrap_or(false));
        let _ = fs::remove_dir_all(&tmp);
        if let Some(z) = res.zip_path {
            let _ = fs::remove_file(z);
        }
    }
}
