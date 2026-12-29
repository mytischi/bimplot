import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as dialogOpen, save as dialogSave } from "@tauri-apps/plugin-dialog";
import type {
  BatchExportResult,
  CatalogResponse,
  ConflictPolicy,
  ExpectedDocument,
  ExportConflictsResult,
  ExportPreset,
  LiveTarget,
  ScheduleExportResult,
  ScheduleItemRef,
  UpdateCheckStatus,
  UpdateInstallResult,
} from "./types";

export const isTauri = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export function makeDefaultPreset(): ExportPreset {
  return {
    schema: "export-preset.v1",
    id: "default",
    name: "Default",
    scope: "sheets",
    formats: ["pdf", "dwg"],
    schedule_formats: ["xlsx", "csv"],
    folder_by_format: true,
    zip: false,
    out_dir: "",
    naming: {
      template: "{Number}_{Name}",
      transliterate: false,
      include_links: false,
    },
    pdf: {
      combine: true,
      combine_only: false,
      combine_by: "",
      paper_mode: "auto",
      paper_format: "A3",
      orientation: "landscape",
      zoom: "100",
      placement: "center",
      color: "color",
      vector: true,
      raster_dpi: 300,
      hide_crop: true,
      hide_ref_planes: true,
      hide_scope_boxes: true,
      hide_unreferenced_tags: true,
    },
    dwg: {
      setup: "",
      version: "2018",
      coordinates: "shared",
      merged_views: true,
      cleanup_pcp: true,
    },
    ifc: {
      version: "IFC4RV",
      detail_level: "low",
      coordinates: "shared",
      view: "",
      phase: "",
      space_boundaries: 0,
      user_psets_file: "",
      param_mapping_file: "",
      class_mapping_file: "",
      visible_only: true,
      export_rooms_in_3d: true,
      export_2d_elements: true,
      ifc_common_psets: true,
      include_site_elevation: true,
      revit_psets: false,
      base_quantities: false,
    },
    images: {
      format: "png",
      width_px: 3840,
      dpi: 300,
    },
    schedules: {
      single_workbook: true,
      delimiter: ";",
      encoding: "utf8-bom",
      include_title: true,
      include_headers: true,
      include_totals: true,
    },
    origin: "user",
  };
}

// Clean mock data only used when previewing in standalone browser outside Tauri
const BROWSER_MOCK_CATALOG: CatalogResponse = {
  document: "Demo_Architecture_AR.rvt",
  path: "D:\\Projects\\Demo\\Demo_Architecture_AR.rvt",
  sheets_count: 5,
  sheets: [
    { id: 101, number: "A-101", name: "План 1-го этажа", section: "AR", revision: "02", paper: "A1" },
    { id: 102, number: "A-102", name: "План типового этажа", section: "AR", revision: "02", paper: "A1" },
    { id: 103, number: "A-201", name: "Разрез 1-1", section: "AR", revision: "01", paper: "A2" },
    { id: 104, number: "A-301", name: "Фасад южный", section: "AR", revision: "03", paper: "A3×3" },
    { id: 105, number: "A-401", name: "Узлы кровли", section: "AR", revision: "01", paper: "A3" },
  ],
  views: [
    { id: 201, name: "3D_Export", view_type: "ThreeD", scale: 100 },
    { id: 202, name: "Этаж 01 — Кладочный", view_type: "FloorPlan", scale: 100 },
  ],
  schedules_count: 2,
  schedules: [
    { id: 301, name: "Экспликация помещений", category: "Rooms", rows: 42 },
    { id: 302, name: "Ведомость дверей", category: "Doors", rows: 18 },
  ],
  dwg_setups: ["AR_GOST_2018", "Standard"],
  views_3d: ["3D_Export", "{3D}"],
  phases: ["New Construction", "Existing"],
};

export async function getInitialTarget(): Promise<string | null> {
  if (!isTauri()) return null;
  return invoke<string | null>("get_initial_target");
}

export async function listTargets(): Promise<LiveTarget[]> {
  if (!isTauri()) {
    return [
      {
        meta: { pid: 1000, pipe_name: "demo", revit_version: "2026", active_document: BROWSER_MOCK_CATALOG.document },
        alive: true,
        ping_ms: 0.4,
        live_initialized: true,
        live_active_document: BROWSER_MOCK_CATALOG.document,
        source_bridge: "bimplot",
        capabilities: ["on_conflict", "cancel_export"],
      },
    ];
  }
  return invoke<LiveTarget[]>("list_targets");
}

export async function getCatalog(target: string | null, includeLinks: boolean): Promise<CatalogResponse> {
  if (!isTauri()) return BROWSER_MOCK_CATALOG;
  return invoke<CatalogResponse>("get_catalog", { target, includeLinks });
}

export async function getPresets(docPath?: string | null): Promise<ExportPreset[]> {
  if (!isTauri()) return [makeDefaultPreset()];
  return invoke<ExportPreset[]>("get_presets", { docPath: docPath ?? null });
}

export async function getPresetDirs(docPath?: string | null): Promise<string[]> {
  if (!isTauri()) return [];
  return invoke<string[]>("get_preset_dirs", { docPath: docPath ?? null });
}

export async function savePreset(preset: ExportPreset): Promise<ExportPreset> {
  if (!isTauri()) return preset;
  return invoke<ExportPreset>("save_preset", { preset });
}

export async function importPresetFile(path: string): Promise<ExportPreset> {
  return invoke<ExportPreset>("import_preset_file", { path });
}

export async function exportPresetFile(preset: ExportPreset, path: string): Promise<void> {
  return invoke<void>("export_preset_file", { preset, path });
}

export async function getDefaultOutDir(docPath?: string | null): Promise<string> {
  if (!isTauri()) return "D:\\Projects\\Demo\\OUT\\2026-12-15";
  return invoke<string>("default_out_dir", { docPath: docPath ?? null });
}

export async function openOutputFolder(path: string): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("open_folder", { path });
}

const demoActiveExports = new Map<string, { cancel: () => void }>();

function runDemoExport(
  total: number,
  outDir: string,
  exportId: string,
  makeZip = false
): Promise<{
  out_dir: string;
  planned_count: number;
  exported_count: number;
  failed_count: number;
  failures: [];
  notices: [];
  zip_path: string | null;
  cancelled: boolean;
  duration_ms: number;
}> {
  const planned = Math.max(1, total);
  const steps = 10;
  const stepMs = 300;
  const startedAt = performance.now();

  return new Promise((resolve) => {
    let step = 0;
    let settled = false;
    let cancelling = false;
    let finishTimer: ReturnType<typeof setTimeout> | null = null;

    const finish = (cancelled: boolean, exportedCount: number) => {
      if (settled) return;
      settled = true;
      clearInterval(interval);
      if (finishTimer !== null) clearTimeout(finishTimer);
      demoActiveExports.delete(exportId);
      const cleanDir = outDir.replace(/[\\/]+$/, "");
      const folderName = cleanDir.split(/[\\/]/).filter(Boolean).pop() || "export";
      resolve({
        out_dir: outDir,
        planned_count: planned,
        exported_count: exportedCount,
        failed_count: 0,
        failures: [],
        notices: [],
        zip_path: !cancelled && makeZip && exportedCount > 0 ? `${cleanDir}\\${folderName}.zip` : null,
        cancelled,
        duration_ms: Math.round(performance.now() - startedAt),
      });
    };

    const interval = setInterval(() => {
      if (cancelling || settled) return;
      step += 1;
      if (step >= steps) {
        finish(false, planned);
      }
    }, stepMs);

    demoActiveExports.set(exportId, {
      cancel: () => {
        if (cancelling || settled) return;
        cancelling = true;
        clearInterval(interval);
        const written = Math.min(planned, Math.max(1, Math.round((planned * step) / steps)));
        finishTimer = setTimeout(() => finish(true, written), 350);
      },
    });
  });
}

export async function checkExportConflicts(params: {
  target: string | null;
  preset: ExportPreset;
  outDir: string;
  selectedIds: number[];
  expectedDocument: ExpectedDocument | null;
  exportId: string;
  scheduleItems: ScheduleItemRef[];
}): Promise<ExportConflictsResult> {
  if (!isTauri()) {
    const cleanDir = (params.outDir || "D:\\Projects\\Demo\\OUT\\2026-12-15").replace(/[\\/]+$/, "");
    const existing =
      params.preset.scope === "schedules"
        ? [
            `${cleanDir}\\XLSX\\schedules.xlsx`,
            `${cleanDir}\\CSV\\Экспликация_помещений.csv`,
          ]
        : [
            `${cleanDir}\\PDF\\A-101_План_1-го_этажа.pdf`,
            `${cleanDir}\\PDF\\A-102_План_типового_этажа.pdf`,
          ];
    const fmtCount =
      params.preset.scope === "schedules"
        ? Math.max(1, params.preset.schedule_formats.length)
        : Math.max(1, params.preset.formats.length);
    const plannedCount = Math.max(existing.length, params.selectedIds.length * fmtCount);

    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        demoActiveExports.delete(params.exportId);
        resolve();
      }, 120);
      demoActiveExports.set(params.exportId, {
        cancel: () => {
          clearTimeout(timer);
          demoActiveExports.delete(params.exportId);
          resolve();
        },
      });
    });

    return {
      existing,
      planned_count: plannedCount,
      can_rename: true,
    };
  }
  return invoke<ExportConflictsResult>("check_export_conflicts", {
    target: params.target,
    preset: params.preset,
    outDir: params.outDir,
    selectedIds: params.selectedIds,
    expectedDocument: params.expectedDocument,
    exportId: params.exportId,
    scheduleItems: params.scheduleItems,
  });
}

export async function cancelExport(
  target: string | null,
  exportId: string
): Promise<boolean> {
  if (!isTauri()) {
    const active = demoActiveExports.get(exportId);
    if (!active) return false;
    active.cancel();
    return true;
  }
  return invoke<boolean>("cancel_export", { target, exportId });
}

export async function runBatchExport(
  target: string | null,
  preset: ExportPreset,
  outDir: string,
  selectedIds: number[],
  expectedDocument: ExpectedDocument | null,
  onConflict: ConflictPolicy,
  exportId: string
): Promise<BatchExportResult> {
  if (!isTauri()) {
    const total = selectedIds.length * Math.max(1, preset.formats.length);
    return runDemoExport(total, outDir, exportId, preset.zip);
  }
  return invoke<BatchExportResult>("run_batch_export", {
    target,
    preset,
    outDir,
    selectedIds,
    expectedDocument,
    onConflict,
    exportId,
  });
}

export async function runSchedulesExport(
  target: string | null,
  preset: ExportPreset,
  outDir: string,
  selectedIds: number[],
  expectedDocument: ExpectedDocument | null,
  onConflict: ConflictPolicy,
  exportId: string
): Promise<ScheduleExportResult> {
  if (!isTauri()) {
    const total = selectedIds.length * Math.max(1, preset.schedule_formats.length);
    const res = await runDemoExport(total, outDir, exportId, preset.zip);
    return {
      ...res,
      files: [],
    };
  }
  return invoke<ScheduleExportResult>("run_schedules_export", {
    target,
    preset,
    outDir,
    selectedIds,
    expectedDocument,
    onConflict,
    exportId,
  });
}

export async function pickFolder(defaultPath?: string): Promise<string | null> {
  if (!isTauri()) return null;
  const picked = await dialogOpen({
    directory: true,
    multiple: false,
    defaultPath: defaultPath || undefined,
  });
  return typeof picked === "string" ? picked : null;
}

export async function pickTxtFile(title: string): Promise<string | null> {
  if (!isTauri()) return null;
  const picked = await dialogOpen({
    title,
    multiple: false,
    filters: [{ name: "Text / Mapping", extensions: ["txt", "csv", "json"] }],
  });
  return typeof picked === "string" ? picked : null;
}

export async function pickYamlToOpen(): Promise<string | null> {
  if (!isTauri()) return null;
  const picked = await dialogOpen({
    multiple: false,
    filters: [{ name: "bimplot Preset", extensions: ["yaml", "yml", "json"] }],
  });
  return typeof picked === "string" ? picked : null;
}

export async function pickYamlToSave(defaultName: string): Promise<string | null> {
  if (!isTauri()) return null;
  const picked = await dialogSave({
    defaultPath: `${defaultName}.yaml`,
    filters: [{ name: "bimplot Preset", extensions: ["yaml", "yml"] }],
  });
  return typeof picked === "string" ? picked : null;
}

export async function listenPresetsChanged(cb: () => void): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen("presets-changed", () => cb());
}

export async function windowMinimize(): Promise<void> {
  if (!isTauri()) return;
  await getCurrentWindow().minimize();
}

export async function windowClose(): Promise<void> {
  if (!isTauri()) return;
  await getCurrentWindow().close();
}

export async function windowStartDragging(): Promise<void> {
  if (!isTauri()) return;
  await getCurrentWindow().startDragging();
}

export async function getAppVersion(): Promise<string> {
  if (!isTauri()) return "0.1.4";
  return invoke<string>("get_app_version");
}

export async function checkUpdate(force: boolean): Promise<UpdateCheckStatus> {
  if (!isTauri()) {
    return {
      current_version: "0.1.4",
      latest_version: "0.1.4",
      update_available: false,
      from_cache: false,
      revit_pending: [],
    };
  }
  return invoke<UpdateCheckStatus>("check_update", { force });
}

export async function installUpdate(version?: string | null): Promise<UpdateInstallResult> {
  return invoke<UpdateInstallResult>("install_update", { version: version ?? null });
}

export async function restartApp(target?: string | null): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("restart_app", { target: target ?? null });
}
