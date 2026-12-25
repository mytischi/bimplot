export type Lang = "ru" | "en";
export type Theme = "dark" | "light";
export type ScopeKind = "sheets" | "views" | "schedules";
export type SettingsTab = "pdf" | "dwg" | "ifc" | "images" | "schedules" | "naming";

export interface InstanceMeta {
  schema_version?: string | null;
  pid: number;
  pipe_name: string;
  bridge?: string | null;
  daemon_version?: string | null;
  target_framework?: string | null;
  revit_version?: string | null;
  revit_build?: string | null;
  revit_name?: string | null;
  started_at?: string | null;
  initialized?: boolean | null;
  active_document?: string | null;
  open_documents?: string[] | null;
  open_documents_count?: number | null;
}

export interface LiveTarget {
  meta: InstanceMeta;
  alive: boolean;
  ping_ms?: number | null;
  live_initialized?: boolean | null;
  live_active_document?: string | null;
  source_bridge: string;
  capabilities?: string[];
}

export interface SheetItem {
  id: number;
  number: string;
  name: string;
  revision?: string;
  current_revision?: string;
  section?: string;
  paper?: string;
  width_mm?: number;
  height_mm?: number;
  is_placeholder?: boolean;
  link?: string;
  source_doc?: string;
  is_linked?: boolean;
}

export interface ViewItem {
  id: number;
  name: string;
  view_type?: string;
  type?: string;
  scale?: number;
  link?: string;
  source_doc?: string;
  is_linked?: boolean;
}

export interface ScheduleItem {
  id: number;
  name: string;
  category?: string;
  rows?: number;
  link?: string;
  source_doc?: string;
  is_linked?: boolean;
}

export interface ProjectInfo {
  project_number?: string;
  project_name?: string;
  building_name?: string;
  client_name?: string;
  issue_date?: string;
  status?: string;
}

export interface CatalogResponse {
  document: string;
  path?: string;
  is_workshared?: boolean;
  project_info?: ProjectInfo;
  sheets_count: number;
  sheets: SheetItem[];
  views: ViewItem[];
  schedules_count: number;
  schedules: ScheduleItem[];
  dwg_setups: string[];
  views_3d: string[];
  phases: Array<string | { id?: number; name: string }>;
  links_count?: number;
}

export interface NamingSettings {
  template: string;
  transliterate: boolean;
  include_links: boolean;
}

export interface PdfSettings {
  combine: boolean;
  combine_only: boolean;
  combine_by: string;
  paper_mode: "auto" | "manual";
  paper_format: string;
  orientation: "auto" | "landscape" | "portrait";
  zoom: "100" | "fit";
  placement: "center" | "offset";
  color: "color" | "grayscale" | "bw";
  vector: boolean;
  raster_dpi: number;
  hide_crop: boolean;
  hide_ref_planes: boolean;
  hide_scope_boxes: boolean;
  hide_unreferenced_tags: boolean;
}

export interface DwgSettings {
  setup: string;
  version: string;
  coordinates: "shared" | "internal";
  merged_views: boolean;
  cleanup_pcp: boolean;
}

export interface IfcSettings {
  version: string;
  detail_level: "extra_low" | "low" | "medium" | "high";
  coordinates: "shared" | "project_base" | "survey" | "internal";
  view: string;
  phase: string;
  space_boundaries: number;
  user_psets_file: string;
  param_mapping_file: string;
  class_mapping_file: string;
  visible_only: boolean;
  export_rooms_in_3d: boolean;
  export_2d_elements: boolean;
  ifc_common_psets: boolean;
  include_site_elevation: boolean;
  revit_psets: boolean;
  base_quantities: boolean;
}

export interface ImageSettings {
  format: "png" | "jpg" | "tiff";
  width_px: number;
  dpi: number;
}

export interface ScheduleSettings {
  single_workbook: boolean;
  delimiter: string;
  encoding: "utf8-bom" | "utf8" | "cp1251";
  include_title: boolean;
  include_headers: boolean;
  include_totals: boolean;
}

export interface ExportPreset {
  schema: string;
  id: string;
  name: string;
  scope: ScopeKind;
  formats: string[];
  schedule_formats: string[];
  folder_by_format: boolean;
  zip: boolean;
  out_dir: string;
  naming: NamingSettings;
  pdf: PdfSettings;
  dwg: DwgSettings;
  ifc: IfcSettings;
  images: ImageSettings;
  schedules: ScheduleSettings;
  source_path?: string | null;
  origin?: string | null;
}

export type ConflictPolicy = "replace" | "rename";

export interface ScheduleItemRef {
  id: number;
  name: string;
}

export interface ExportConflictsResult {
  existing: string[];
  planned_count: number;
  can_rename: boolean;
  cancelled?: boolean;
}

export interface ExpectedDocument {
  title: string;
  path: string;
}

export interface ExportFailure {
  format: string;
  message: string;
}

export interface BatchExportResult {
  document?: string;
  out_dir: string;
  dry_run?: boolean;
  planned_count?: number;
  exported_count: number;
  failed_count?: number;
  failures?: ExportFailure[];
  notices?: string[];
  combined_pdfs?: string[];
  zip_path?: string | null;
  warnings?: string[];
  duration_ms?: number;
  cancelled?: boolean;
}

export interface ScheduleExportResult {
  out_dir: string;
  planned_count?: number;
  exported_count: number;
  failed_count?: number;
  failures?: ExportFailure[];
  notices?: string[];
  files: string[];
  zip_path?: string | null;
  cancelled?: boolean;
}

export interface UpdateCheckStatus {
  current_version: string;
  latest_version?: string | null;
  update_available: boolean;
  release_url?: string | null;
  from_cache: boolean;
  revit_pending: string[];
  error?: string | null;
}

export interface UpdateInstallResult {
  ok: boolean;
  already_up_to_date: boolean;
  previous_version: string;
  installed_version: string;
  install_dir: string;
  sha256_verified: boolean;
  sha256: string;
  revit_updated: string[];
  revit_pending: string[];
  restart_required: boolean;
}
