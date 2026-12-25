use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportPreset {
    pub schema: String,
    pub id: String,
    pub name: String,
    pub scope: String, // "sheets" | "views" | "schedules"
    pub formats: Vec<String>,
    pub schedule_formats: Vec<String>,
    pub folder_by_format: bool,
    pub zip: bool,
    pub out_dir: String,
    pub naming: NamingSettings,
    pub pdf: PdfSettings,
    pub dwg: DwgSettings,
    pub ifc: IfcSettings,
    pub images: ImageSettings,
    pub schedules: ScheduleSettings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>, // "user" | "project"
}

impl Default for ExportPreset {
    fn default() -> Self {
        Self {
            schema: "export-preset.v1".to_string(),
            id: "default".to_string(),
            name: "Default".to_string(),
            scope: "sheets".to_string(),
            formats: vec!["pdf".into(), "dwg".into()],
            schedule_formats: vec!["xlsx".into(), "csv".into()],
            folder_by_format: true,
            zip: false,
            out_dir: String::new(),
            naming: NamingSettings::default(),
            pdf: PdfSettings::default(),
            dwg: DwgSettings::default(),
            ifc: IfcSettings::default(),
            images: ImageSettings::default(),
            schedules: ScheduleSettings::default(),
            source_path: None,
            origin: Some("user".to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NamingSettings {
    pub template: String,
    pub transliterate: bool,
    pub include_links: bool,
}

impl Default for NamingSettings {
    fn default() -> Self {
        Self {
            template: "{Number}_{Name}".to_string(),
            transliterate: false,
            include_links: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PdfSettings {
    pub combine: bool,
    pub combine_only: bool,
    pub combine_by: String,
    pub paper_mode: String,   // "auto" | "manual"
    pub paper_format: String, // "A0".."A4"
    pub orientation: String,  // "auto" | "landscape" | "portrait"
    pub zoom: String,         // "100" | "fit"
    pub placement: String,    // "center" | "offset"
    pub color: String,        // "color" | "grayscale" | "bw"
    pub vector: bool,
    pub raster_dpi: u32,
    pub hide_crop: bool,
    pub hide_ref_planes: bool,
    pub hide_scope_boxes: bool,
    pub hide_unreferenced_tags: bool,
}

impl Default for PdfSettings {
    fn default() -> Self {
        Self {
            combine: true,
            combine_only: false,
            combine_by: String::new(),
            paper_mode: "auto".to_string(),
            paper_format: "A3".to_string(),
            orientation: "landscape".to_string(),
            zoom: "100".to_string(),
            placement: "center".to_string(),
            color: "color".to_string(),
            vector: true,
            raster_dpi: 300,
            hide_crop: true,
            hide_ref_planes: true,
            hide_scope_boxes: true,
            hide_unreferenced_tags: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DwgSettings {
    pub setup: String,
    pub version: String,     // "2018" | "2013" | "2010" | "2007"
    pub coordinates: String, // "shared" | "internal"
    pub merged_views: bool,
    pub cleanup_pcp: bool,
}

impl Default for DwgSettings {
    fn default() -> Self {
        Self {
            setup: String::new(),
            version: "2018".to_string(),
            coordinates: "shared".to_string(),
            merged_views: true,
            cleanup_pcp: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct IfcSettings {
    pub version: String,            // "IFC4RV" | "IFC4DTV" | "IFC2x3CV2"
    pub detail_level: String,       // "extra_low" | "low" | "medium" | "high"
    pub coordinates: String,        // "shared" | "project_base" | "survey" | "internal"
    pub view: String,
    pub phase: String,
    pub space_boundaries: u8,       // 0 | 1 | 2
    pub user_psets_file: String,
    pub param_mapping_file: String,
    pub class_mapping_file: String,
    pub visible_only: bool,
    pub export_rooms_in_3d: bool,
    pub export_2d_elements: bool,
    pub ifc_common_psets: bool,
    pub include_site_elevation: bool,
    pub revit_psets: bool,
    pub base_quantities: bool,
}

impl Default for IfcSettings {
    fn default() -> Self {
        Self {
            version: "IFC4RV".to_string(),
            detail_level: "low".to_string(),
            coordinates: "shared".to_string(),
            view: String::new(),
            phase: String::new(),
            space_boundaries: 0,
            user_psets_file: String::new(),
            param_mapping_file: String::new(),
            class_mapping_file: String::new(),
            visible_only: true,
            export_rooms_in_3d: true,
            export_2d_elements: true,
            ifc_common_psets: true,
            include_site_elevation: true,
            revit_psets: false,
            base_quantities: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageSettings {
    pub format: String, // "png" | "jpg" | "tiff"
    pub width_px: u32,
    pub dpi: u32,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            format: "png".to_string(),
            width_px: 3840,
            dpi: 300,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleSettings {
    pub single_workbook: bool,
    pub delimiter: String, // ";" | "," | "\t"
    pub encoding: String,  // "utf8-bom" | "utf8" | "cp1251"
    pub include_title: bool,
    pub include_headers: bool,
    pub include_totals: bool,
}

impl Default for ScheduleSettings {
    fn default() -> Self {
        Self {
            single_workbook: true,
            delimiter: ";".to_string(),
            encoding: "utf8-bom".to_string(),
            include_title: true,
            include_headers: true,
            include_totals: true,
        }
    }
}

pub fn user_presets_dir() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(local).join("bimplot").join("presets")
}

pub fn bimmux_presets_dir() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(local).join("bimmux").join("presets")
}

pub fn bimpipe_presets_dir() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(local).join("bimpipe").join("presets")
}

pub fn watch_dirs(doc_path: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = vec![user_presets_dir(), bimmux_presets_dir(), bimpipe_presets_dir()];
    if let Some(dp) = doc_path {
        if let Some(parent) = Path::new(dp).parent() {
            if parent.exists() {
                dirs.push(parent.join(".bimplot").join("presets"));
                dirs.push(parent.join(".bimmux").join("presets"));
                dirs.push(parent.join(".bimpipe").join("presets"));
            }
        }
    }
    dirs
}

pub fn ensure_default_presets() {
    let dir = user_presets_dir();
    let _ = fs::create_dir_all(&dir);
    let has_any = fs::read_dir(&dir)
        .map(|it| {
            it.flatten()
                .any(|e| matches!(e.path().extension().and_then(|s| s.to_str()), Some("yaml" | "yml")))
        })
        .unwrap_or(false);
    if has_any {
        return;
    }

    let default_preset = ExportPreset::default();
    let _ = write_preset_to_path(&default_preset, &dir.join("default.yaml"));
}

pub fn list_presets(doc_path: Option<&str>) -> Vec<ExportPreset> {
    ensure_default_presets();
    let mut out = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    let mut sources: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(dp) = doc_path {
        if let Some(parent) = Path::new(dp).parent() {
            sources.push(("project", parent.join(".bimplot").join("presets")));
            sources.push(("project", parent.join(".bimmux").join("presets")));
            sources.push(("project", parent.join(".bimpipe").join("presets")));
        }
    }
    sources.push(("user", user_presets_dir()));
    sources.push(("user", bimmux_presets_dir()));
    sources.push(("user", bimpipe_presets_dir()));

    for (origin, dir) in sources {
        if !dir.exists() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| matches!(p.extension().and_then(|s| s.to_str()), Some("yaml" | "yml" | "json")))
            .collect();
        files.sort();

        for path in files {
            if let Ok(mut preset) = load_preset_from_path(&path) {
                if preset.id.trim().is_empty() {
                    preset.id = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("preset")
                        .to_string();
                }
                if preset.name.trim().is_empty() {
                    preset.name = preset.id.clone();
                }
                if seen_ids.insert(preset.id.clone()) {
                    preset.source_path = Some(path.to_string_lossy().to_string());
                    preset.origin = Some(origin.to_string());
                    out.push(preset);
                }
            }
        }
    }

    out
}

fn is_json_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|e| e.eq_ignore_ascii_case("json"))
        .unwrap_or(false)
}

fn is_preset_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|e| {
            e.eq_ignore_ascii_case("yaml")
                || e.eq_ignore_ascii_case("yml")
                || e.eq_ignore_ascii_case("json")
        })
        .unwrap_or(false)
}

pub fn load_preset_from_path(path: &Path) -> Result<ExportPreset, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed reading '{}': {}", path.display(), e))?;
    let clean = raw.trim_start_matches('\u{FEFF}');
    let mut preset: ExportPreset = if is_json_path(path) {
        serde_json::from_str(clean)
            .map_err(|e| format!("Invalid preset JSON '{}': {}", path.display(), e))?
    } else {
        serde_yaml_ng::from_str(clean)
            .map_err(|e| format!("Invalid preset YAML '{}': {}", path.display(), e))?
    };
    // Never trust source_path or origin persisted inside a preset file.
    preset.source_path = None;
    preset.origin = None;
    Ok(preset)
}

static PRESET_TMP_SEQ: AtomicUsize = AtomicUsize::new(1);

pub fn write_preset_to_path(preset: &ExportPreset, path: &Path) -> Result<(), String> {
    let mut clean = preset.clone();
    clean.source_path = None;
    clean.origin = None;

    let content = if is_json_path(path) {
        let mut s = serde_json::to_string_pretty(&clean)
            .map_err(|e| format!("Failed serializing preset JSON: {}", e))?;
        s.push('\n');
        s
    } else {
        serde_yaml_ng::to_string(&clean)
            .map_err(|e| format!("Failed serializing preset YAML: {}", e))?
    };

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed creating '{}': {}", parent.display(), e))?;

    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("preset");
    let seq = PRESET_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{}.{}.{}.tmp", fname, std::process::id(), seq));

    let write_res = (|| -> Result<(), String> {
        let mut f = File::create(&tmp_path)
            .map_err(|e| format!("Failed creating temporary preset '{}': {}", tmp_path.display(), e))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("Failed writing temporary preset '{}': {}", tmp_path.display(), e))?;
        f.sync_all()
            .map_err(|e| format!("Failed flushing temporary preset '{}': {}", tmp_path.display(), e))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed writing '{}': {}", path.display(), e));
    }

    Ok(())
}

fn is_project_preset_dir(canon_parent: &Path) -> bool {
    let is_presets = canon_parent
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.eq_ignore_ascii_case("presets"))
        .unwrap_or(false);
    if !is_presets {
        return false;
    }
    canon_parent
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .map(|s| {
            s.eq_ignore_ascii_case(".bimplot")
                || s.eq_ignore_ascii_case(".bimmux")
                || s.eq_ignore_ascii_case(".bimpipe")
        })
        .unwrap_or(false)
}

fn classify_allowed_preset_path(path: &Path, known_user_dirs: &[PathBuf]) -> Option<&'static str> {
    if !is_preset_ext(path) {
        return None;
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    path.file_name()?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || meta.is_dir() {
            return None;
        }
    }
    let parent = path.parent()?;
    let canon_parent = fs::canonicalize(parent).ok()?;
    for dir in known_user_dirs {
        if let Ok(canon_dir) = fs::canonicalize(dir) {
            if canon_dir == canon_parent {
                return Some("user");
            }
        }
    }
    if is_project_preset_dir(&canon_parent) {
        return Some("project");
    }
    None
}

pub fn save_user_preset(preset: &ExportPreset) -> Result<ExportPreset, String> {
    save_user_preset_in(
        preset,
        &[user_presets_dir(), bimmux_presets_dir(), bimpipe_presets_dir()],
    )
}

pub fn save_user_preset_in(
    preset: &ExportPreset,
    known_user_dirs: &[PathBuf],
) -> Result<ExportPreset, String> {
    let user_dir = known_user_dirs
        .first()
        .ok_or_else(|| "No user preset directory configured.".to_string())?;

    let has_id = !preset.id.trim().is_empty();
    let existing_target = if has_id {
        preset
            .source_path
            .as_deref()
            .map(Path::new)
            .filter(|p| p.exists())
            .and_then(|p| {
                classify_allowed_preset_path(p, known_user_dirs)
                    .map(|origin| (p.to_path_buf(), origin))
            })
    } else {
        None
    };

    if let Some((target, origin)) = existing_target {
        let mut saved = preset.clone();
        saved.id = preset.id.trim().to_string();
        write_preset_to_path(&saved, &target)?;
        saved.source_path = Some(target.to_string_lossy().to_string());
        saved.origin = Some(origin.to_string());
        return Ok(saved);
    }

    fs::create_dir_all(user_dir)
        .map_err(|e| format!("Failed creating '{}': {}", user_dir.display(), e))?;

    let mut used_ids: HashSet<String> = HashSet::new();
    let mut used_stems: HashSet<String> = HashSet::new();
    for (idx, dir) in known_user_dirs.iter().enumerate() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if !is_preset_ext(&p) {
                continue;
            }
            if idx == 0 {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    used_stems.insert(stem.to_ascii_lowercase());
                }
            }
            if let Ok(existing) = load_preset_from_path(&p) {
                if !existing.id.trim().is_empty() {
                    used_ids.insert(existing.id.trim().to_ascii_lowercase());
                }
            }
        }
    }

    let base = slugify(if preset.id.trim().is_empty() {
        &preset.name
    } else {
        &preset.id
    });
    let mut cand = base.clone();
    let mut n = 2usize;
    while used_ids.contains(&cand.to_ascii_lowercase())
        || used_stems.contains(&cand.to_ascii_lowercase())
        || user_dir.join(format!("{}.yaml", cand)).exists()
        || user_dir.join(format!("{}.yml", cand)).exists()
        || user_dir.join(format!("{}.json", cand)).exists()
    {
        cand = format!("{}-{}", base, n);
        n += 1;
    }

    let target = user_dir.join(format!("{}.yaml", cand));
    let mut saved = preset.clone();
    saved.id = cand;
    write_preset_to_path(&saved, &target)?;
    saved.source_path = Some(target.to_string_lossy().to_string());
    saved.origin = Some("user".to_string());
    Ok(saved)
}

fn transliterate_cyrillic(ch: char) -> Option<&'static str> {
    match ch {
        'А' | 'а' => Some("a"),
        'Б' | 'б' => Some("b"),
        'В' | 'в' => Some("v"),
        'Г' | 'г' => Some("g"),
        'Д' | 'д' => Some("d"),
        'Е' | 'е' => Some("e"),
        'Ё' | 'ё' => Some("yo"),
        'Ж' | 'ж' => Some("zh"),
        'З' | 'з' => Some("z"),
        'И' | 'и' => Some("i"),
        'Й' | 'й' => Some("y"),
        'К' | 'к' => Some("k"),
        'Л' | 'л' => Some("l"),
        'М' | 'м' => Some("m"),
        'Н' | 'н' => Some("n"),
        'О' | 'о' => Some("o"),
        'П' | 'п' => Some("p"),
        'Р' | 'р' => Some("r"),
        'С' | 'с' => Some("s"),
        'Т' | 'т' => Some("t"),
        'У' | 'у' => Some("u"),
        'Ф' | 'ф' => Some("f"),
        'Х' | 'х' => Some("kh"),
        'Ц' | 'ц' => Some("ts"),
        'Ч' | 'ч' => Some("ch"),
        'Ш' | 'ш' => Some("sh"),
        'Щ' | 'щ' => Some("shch"),
        'Ъ' | 'ъ' => Some(""),
        'Ы' | 'ы' => Some("y"),
        'Ь' | 'ь' => Some(""),
        'Э' | 'э' => Some("e"),
        'Ю' | 'ю' => Some("yu"),
        'Я' | 'я' => Some("ya"),
        'І' | 'і' => Some("i"),
        'Ї' | 'ї' => Some("yi"),
        'Є' | 'є' => Some("ye"),
        'Ґ' | 'ґ' => Some("g"),
        'Ў' | 'ў' => Some("u"),
        _ => None,
    }
}

pub fn slugify(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if let Some(tr) = transliterate_cyrillic(ch) {
            out.push_str(tr);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        format!(
            "preset-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(1)
        )
    } else {
        trimmed.to_string()
    }
}

/// Converts an `ExportPreset` + runtime selection into the `batch_export` JSON-RPC params accepted by both
/// `Bimplot.RevitBridge` and `Bimmux.RevitDaemon`.
pub fn preset_to_rpc_params(preset: &ExportPreset, out_dir: &str, selected_ids: &[i64], dry_run: bool) -> Value {
    let has = |f: &str| preset.formats.iter().any(|x| x.eq_ignore_ascii_case(f));
    let folder_by = if preset.folder_by_format { "{Format}" } else { "" };

    let pdf_paper = if preset.pdf.paper_mode.eq_ignore_ascii_case("manual") {
        preset.pdf.paper_format.as_str()
    } else {
        "default"
    };
    let pdf_orient = if preset.pdf.paper_mode.eq_ignore_ascii_case("manual") {
        preset.pdf.orientation.as_str()
    } else {
        "auto"
    };

    json!({
        "dry_run": dry_run,
        "out_dir": out_dir,
        "selection": {
            "kind": preset.scope,
            "ids": selected_ids,
            "include_links": preset.naming.include_links
        },
        "naming": {
            "template": preset.naming.template,
            "folder_by": folder_by,
            "transliterate": preset.naming.transliterate
        },
        "formats": {
            "pdf": {
                "enabled": has("pdf"),
                "combine": preset.pdf.combine,
                "combine_only": preset.pdf.combine_only,
                "combine_by": preset.pdf.combine_by,
                "paper_format": pdf_paper,
                "orientation": pdf_orient,
                "zoom": preset.pdf.zoom,
                "placement": preset.pdf.placement,
                "color": preset.pdf.color,
                "vector": preset.pdf.vector,
                "raster_dpi": preset.pdf.raster_dpi,
                "hide_crop": preset.pdf.hide_crop,
                "hide_ref_planes": preset.pdf.hide_ref_planes,
                "hide_scope_boxes": preset.pdf.hide_scope_boxes,
                "hide_unreferenced_tags": preset.pdf.hide_unreferenced_tags
            },
            "dwg": {
                "enabled": has("dwg"),
                "setup": preset.dwg.setup,
                "version": preset.dwg.version,
                "shared_coords": !preset.dwg.coordinates.eq_ignore_ascii_case("internal"),
                "merged_views": preset.dwg.merged_views,
                "cleanup_pcp": preset.dwg.cleanup_pcp
            },
            "ifc": {
                "enabled": has("ifc"),
                "version": preset.ifc.version,
                "detail_level": preset.ifc.detail_level,
                "coordinates": preset.ifc.coordinates,
                "view": preset.ifc.view,
                "phase": preset.ifc.phase,
                "space_boundaries": preset.ifc.space_boundaries,
                "user_psets_file": preset.ifc.user_psets_file,
                "param_mapping_file": preset.ifc.param_mapping_file,
                "class_mapping_file": preset.ifc.class_mapping_file,
                "visible_only": preset.ifc.visible_only,
                "export_rooms_in_3d": preset.ifc.export_rooms_in_3d,
                "export_2d_elements": preset.ifc.export_2d_elements,
                "ifc_common_psets": preset.ifc.ifc_common_psets,
                "include_site_elevation": preset.ifc.include_site_elevation,
                "revit_psets": preset.ifc.revit_psets,
                "base_quantities": preset.ifc.base_quantities
            },
            "images": {
                "enabled": has("png") || has("jpg") || has("tiff"),
                "format": preset.images.format,
                "width_px": preset.images.width_px,
                "dpi": preset.images.dpi
            }
        },
        "post": {
            "zip": preset.zip,
            "manifest": true
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static PRESET_TEST_SEQ: AtomicUsize = AtomicUsize::new(1);

    fn temp_root(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bimplot_preset_{}_{}_{}",
            label,
            std::process::id(),
            PRESET_TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn preset_yaml_roundtrip_and_rpc_mapping() {
        let mut p = ExportPreset::default();
        p.pdf.paper_mode = "manual".into();
        p.pdf.paper_format = "A2".into();
        p.ifc.version = "IFC4RV".into();
        p.ifc.detail_level = "low".into();
        p.ifc.user_psets_file = r"C:\AGR\UserPsets.txt".into();

        let yaml = serde_yaml_ng::to_string(&p).unwrap();
        let back: ExportPreset = serde_yaml_ng::from_str(&yaml).unwrap();
        assert_eq!(back.pdf.paper_format, "A2");
        assert_eq!(back.ifc.user_psets_file, r"C:\AGR\UserPsets.txt");

        let rpc = preset_to_rpc_params(&back, r"D:\OUT", &[101, 102], true);
        assert_eq!(rpc["formats"]["pdf"]["paper_format"], "A2");
        assert_eq!(rpc["naming"]["folder_by"], "{Format}");
        assert_eq!(rpc["formats"]["ifc"]["detail_level"], "low");
        assert!(rpc["formats"]["ifc"].get("store_ifc_guid").is_none());

        // Verify Windows PowerShell UTF-8 BOM YAML loads cleanly
        let root = temp_root("bom");
        let tmp_bom = root.join("bom.yaml");
        fs::write(&tmp_bom, format!("\u{FEFF}{}", yaml)).unwrap();
        let from_bom = load_preset_from_path(&tmp_bom).unwrap();
        assert_eq!(from_bom.pdf.paper_format, "A2");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn slugify_transliterates_cyrillic_distinctly() {
        assert_eq!(slugify("ПД PDF"), "pd-pdf");
        assert_eq!(slugify("РД PDF"), "rd-pdf");
        assert_eq!(slugify("Щит/Ёлка"), "shchit-yolka");
        assert_eq!(slugify("Объект №1"), "obekt-1");
    }

    #[test]
    fn saving_new_or_imported_presets_never_overwrites_existing() {
        let root = temp_root("no_overwrite");
        let user_dir = root.join("bimplot").join("presets");
        let bimmux_dir = root.join("bimmux").join("presets");
        let bimpipe_dir = root.join("bimpipe").join("presets");
        let dirs = vec![user_dir.clone(), bimmux_dir, bimpipe_dir];

        // 1. Two Cyrillic presets with empty id get distinct transliterated files
        let p1 = ExportPreset {
            id: String::new(),
            name: "ПД PDF".into(),
            source_path: None,
            ..Default::default()
        };
        let s1 = save_user_preset_in(&p1, &dirs).unwrap();
        assert_eq!(s1.id, "pd-pdf");
        assert_eq!(Path::new(s1.source_path.as_deref().unwrap()), user_dir.join("pd-pdf.yaml"));

        let p2 = ExportPreset {
            id: String::new(),
            name: "РД PDF".into(),
            source_path: None,
            ..Default::default()
        };
        let s2 = save_user_preset_in(&p2, &dirs).unwrap();
        assert_eq!(s2.id, "rd-pdf");
        assert_eq!(Path::new(s2.source_path.as_deref().unwrap()), user_dir.join("rd-pdf.yaml"));

        // 2. Duplicate new preset name gets -2 suffix instead of replacing pd-pdf.yaml
        let s3 = save_user_preset_in(&p1, &dirs).unwrap();
        assert_eq!(s3.id, "pd-pdf-2");
        assert_eq!(Path::new(s3.source_path.as_deref().unwrap()), user_dir.join("pd-pdf-2.yaml"));

        // 3. Importing a preset with an already-taken id gets -3 suffix
        let imported = ExportPreset {
            id: "pd-pdf".into(),
            name: "Imported PD".into(),
            source_path: None,
            ..Default::default()
        };
        let s4 = save_user_preset_in(&imported, &dirs).unwrap();
        assert_eq!(s4.id, "pd-pdf-3");
        assert!(user_dir.join("pd-pdf.yaml").exists());
        assert!(user_dir.join("pd-pdf-2.yaml").exists());
        assert!(user_dir.join("pd-pdf-3.yaml").exists());

        // 4. Updating an existing preset (id + valid source_path) updates in place
        let mut edited = s1.clone();
        edited.name = "ПД PDF Updated".into();
        let s1_updated = save_user_preset_in(&edited, &dirs).unwrap();
        assert_eq!(s1_updated.id, "pd-pdf");
        assert_eq!(s1_updated.source_path, s1.source_path);
        let reloaded = load_preset_from_path(&user_dir.join("pd-pdf.yaml")).unwrap();
        assert_eq!(reloaded.name, "ПД PDF Updated");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn loaded_files_ignore_source_path_and_save_restricts_write_location() {
        let root = temp_root("security");
        let user_dir = root.join("bimplot").join("presets");
        let outside_file = root.join("outside.yaml");
        fs::write(&outside_file, "SENTINEL_DO_NOT_OVERWRITE").unwrap();

        let malicious_file = root.join("malicious.yaml");
        fs::write(
            &malicious_file,
            format!(
                "schema: export-preset.v1\nid: evil\nname: Evil\nsource_path: {}\norigin: project\n",
                outside_file.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();

        // Reading from disk strips source_path and origin
        let loaded = load_preset_from_path(&malicious_file).unwrap();
        assert!(loaded.source_path.is_none());
        assert!(loaded.origin.is_none());

        // Even if UI/caller passes an arbitrary outside source_path, save refuses to overwrite it
        let mut spoofed = loaded.clone();
        spoofed.source_path = Some(outside_file.to_string_lossy().to_string());
        let saved = save_user_preset_in(&spoofed, std::slice::from_ref(&user_dir)).unwrap();
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "SENTINEL_DO_NOT_OVERWRITE");
        assert_eq!(
            Path::new(saved.source_path.as_deref().unwrap()),
            user_dir.join("evil.yaml")
        );

        // Nested subfolder under presets is also rejected
        let nested = user_dir.join("sub").join("nested.yaml");
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        fs::write(&nested, "NESTED_SENTINEL").unwrap();
        let nested_preset = ExportPreset {
            id: "nested".into(),
            source_path: Some(nested.to_string_lossy().to_string()),
            ..Default::default()
        };
        let saved_nested = save_user_preset_in(&nested_preset, std::slice::from_ref(&user_dir)).unwrap();
        assert_eq!(fs::read_to_string(&nested).unwrap(), "NESTED_SENTINEL");
        assert_eq!(
            Path::new(saved_nested.source_path.as_deref().unwrap()),
            user_dir.join("nested.yaml")
        );

        // Project .bimplot/presets/*.yaml IS allowed for in-place updates
        let proj_dir = root.join("MyProject").join(".bimplot").join("presets");
        fs::create_dir_all(&proj_dir).unwrap();
        let proj_file = proj_dir.join("project-pd.yaml");
        write_preset_to_path(&ExportPreset::default(), &proj_file).unwrap();
        let mut proj_preset = load_preset_from_path(&proj_file).unwrap();
        proj_preset.id = "project-pd".into();
        proj_preset.name = "Updated Project Preset".into();
        proj_preset.source_path = Some(proj_file.to_string_lossy().to_string());
        let saved_proj = save_user_preset_in(&proj_preset, std::slice::from_ref(&user_dir)).unwrap();
        assert_eq!(saved_proj.origin.as_deref(), Some("project"));
        assert_eq!(Path::new(saved_proj.source_path.as_deref().unwrap()), proj_file);
        assert_eq!(load_preset_from_path(&proj_file).unwrap().name, "Updated Project Preset");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saving_json_preset_writes_valid_json_atomically_and_ignores_legacy_store_ifc_guid() {
        let root = temp_root("json_legacy");
        let user_dir = root.join("bimplot").join("presets");
        fs::create_dir_all(&user_dir).unwrap();

        let json_path = user_dir.join("legacy.json");
        fs::write(
            &json_path,
            r#"{
                "schema": "export-preset.v1",
                "id": "legacy",
                "name": "Legacy JSON",
                "ifc": {
                    "version": "IFC4RV",
                    "store_ifc_guid": true
                }
            }"#,
        )
        .unwrap();

        let mut loaded = load_preset_from_path(&json_path).unwrap();
        assert_eq!(loaded.id, "legacy");
        assert_eq!(loaded.ifc.version, "IFC4RV");

        loaded.name = "Legacy JSON Updated".into();
        loaded.source_path = Some(json_path.to_string_lossy().to_string());
        let saved = save_user_preset_in(&loaded, std::slice::from_ref(&user_dir)).unwrap();
        assert_eq!(Path::new(saved.source_path.as_deref().unwrap()), json_path);

        let raw = fs::read_to_string(&json_path).unwrap();
        let parsed: Value = serde_json::from_str(&raw).expect("saved .json preset must be valid JSON");
        assert_eq!(parsed["name"], json!("Legacy JSON Updated"));
        assert!(parsed["ifc"].get("store_ifc_guid").is_none());

        // No leftover .tmp files in directory
        let leftovers: Vec<_> = fs::read_dir(&user_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"))
            .collect();
        assert!(leftovers.is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
