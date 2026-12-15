use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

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
            id: "cd-issue".to_string(),
            name: "Выдача ПД".to_string(),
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
    pub store_ifc_guid: bool,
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
            store_ifc_guid: false,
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

pub fn bimpipe_presets_dir() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(local).join("bimpipe").join("presets")
}

pub fn watch_dirs(doc_path: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = vec![user_presets_dir(), bimpipe_presets_dir()];
    if let Some(dp) = doc_path {
        if let Some(parent) = Path::new(dp).parent() {
            if parent.exists() {
                dirs.push(parent.join(".bimplot").join("presets"));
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

    let pd = ExportPreset::default();
    let _ = write_preset_to_path(&pd, &dir.join("cd-issue.yaml"));

    let review = ExportPreset {
        id: "review-pdf".to_string(),
        name: "На проверку · PDF".to_string(),
        formats: vec!["pdf".into()],
        folder_by_format: false,
        zip: false,
        pdf: PdfSettings {
            combine: true,
            combine_only: true,
            ..PdfSettings::default()
        },
        ..ExportPreset::default()
    };
    let _ = write_preset_to_path(&review, &dir.join("review-pdf.yaml"));
}

pub fn list_presets(doc_path: Option<&str>) -> Vec<ExportPreset> {
    ensure_default_presets();
    let mut out = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    let mut sources: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(dp) = doc_path {
        if let Some(parent) = Path::new(dp).parent() {
            sources.push(("project", parent.join(".bimplot").join("presets")));
            sources.push(("project", parent.join(".bimpipe").join("presets")));
        }
    }
    sources.push(("user", user_presets_dir()));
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

pub fn load_preset_from_path(path: &Path) -> Result<ExportPreset, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("Failed reading '{}': {}", path.display(), e))?;
    let clean = raw.trim_start_matches('\u{FEFF}');
    if path.extension().and_then(|s| s.to_str()) == Some("json") {
        serde_json::from_str(clean).map_err(|e| format!("Invalid preset JSON '{}': {}", path.display(), e))
    } else {
        serde_yaml_ng::from_str(clean).map_err(|e| format!("Invalid preset YAML '{}': {}", path.display(), e))
    }
}

pub fn write_preset_to_path(preset: &ExportPreset, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating '{}': {}", parent.display(), e))?;
    }
    let mut clean = preset.clone();
    clean.source_path = None;
    clean.origin = None;
    let yaml = serde_yaml_ng::to_string(&clean).map_err(|e| format!("Failed serializing preset YAML: {}", e))?;
    fs::write(path, yaml).map_err(|e| format!("Failed writing '{}': {}", path.display(), e))
}

pub fn save_user_preset(preset: &ExportPreset) -> Result<ExportPreset, String> {
    let slug = slugify(if preset.id.trim().is_empty() { &preset.name } else { &preset.id });
    let target = if let Some(ref existing) = preset.source_path {
        let p = PathBuf::from(existing);
        if p.exists() { p } else { user_presets_dir().join(format!("{}.yaml", slug)) }
    } else {
        user_presets_dir().join(format!("{}.yaml", slug))
    };

    let mut saved = preset.clone();
    saved.id = slug;
    write_preset_to_path(&saved, &target)?;
    saved.source_path = Some(target.to_string_lossy().to_string());
    saved.origin = Some("user".to_string());
    Ok(saved)
}

pub fn slugify(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch.is_whitespace())
            && !out.ends_with('-')
            && !out.is_empty()
        {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        format!("preset-{}", std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(1))
    } else {
        trimmed.to_string()
    }
}

/// Converts an `ExportPreset` + runtime selection into the `batch_export` JSON-RPC params accepted by both
/// `Bimplot.RevitBridge` and `Bimpipe.RevitDaemon`.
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
                "store_ifc_guid": preset.ifc.store_ifc_guid,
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

        // Verify Windows PowerShell UTF-8 BOM YAML loads cleanly
        let tmp_bom = std::env::temp_dir().join(format!("bimplot_bom_{}.yaml", std::process::id()));
        fs::write(&tmp_bom, format!("\u{FEFF}{}", yaml)).unwrap();
        let from_bom = load_preset_from_path(&tmp_bom).unwrap();
        let _ = fs::remove_file(&tmp_bom);
        assert_eq!(from_bom.pdf.paper_format, "A2");
    }
}
