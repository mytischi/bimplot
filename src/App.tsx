import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUp,
  Check,
  ChevronDown,
  Download,
  Folder,
  FolderOpen,
  Layers,
  Minus,
  Moon,
  Plus,
  RefreshCw,
  RotateCw,
  Save,
  Search,
  Settings,
  Share2,
  SlidersHorizontal,
  Sun,
  X,
} from "lucide-react";
import {
  cancelExport,
  checkExportConflicts,
  checkUpdate,
  exportPresetFile,
  getAppVersion,
  getCatalog,
  getDefaultOutDir,
  getInitialTarget,
  getPresetDirs,
  getPresets,
  importPresetFile,
  installUpdate,
  listenPresetsChanged,
  listTargets,
  makeDefaultPreset,
  openOutputFolder,
  pickFolder,
  pickTxtFile,
  pickYamlToOpen,
  pickYamlToSave,
  restartApp,
  runBatchExport,
  runSchedulesExport,
  savePreset,
  windowClose,
  windowMinimize,
  windowStartDragging,
} from "./api";
import {
  CANCEL_GUARD_MS,
  chooseOnConflict,
  classifyExportOutcome,
  classifyUpdateError,
  documentKey,
  getCancelButtonState,
  isDocumentChangedError,
  resolveSelectionAfterRefresh,
} from "./exportOutcome";
import {
  renderItemStem,
  resolveFileNames,
  resolveScheduleNames,
  sanitizeScheduleName,
  type NamingContext,
  type NamingItem,
} from "./filenames";
import { t } from "./i18n";
import type {
  CatalogResponse,
  ConflictPolicy,
  ExpectedDocument,
  ExportConflictsResult,
  ExportFailure,
  ExportPreset,
  Lang,
  LiveTarget,
  ScheduleItemRef,
  ScopeKind,
  SettingsTab,
  Theme,
} from "./types";

function createExportId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `exp-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

function basename(path: string): string {
  if (!path) return "";
  const parts = path.replace(/\\/g, "/").split("/");
  return parts[parts.length - 1] || path;
}

function shortPath(path: string): string {
  if (!path) return "";
  const norm = path.replace(/\\/g, "/").replace(/\/+$/, "");
  const parts = norm.split("/").filter(Boolean);
  if (parts.length <= 3) return norm;
  return parts.slice(-3).join("/");
}

function serializeForDirtyCheck(p: ExportPreset): string {
  const { source_path: _s, origin: _o, out_dir: _d, ...rest } = p;
  return JSON.stringify(rest);
}

interface RowEntry {
  id: number;
  kind: "sheet" | "view" | "schedule";
  code: string;
  name: string;
  paper: string;
  section: string;
  revision: string;
  link: string;
}

interface NoticeState {
  kind: "ok" | "err" | "neutral";
  text: string;
  openPath?: string;
  failures?: ExportFailure[];
  notices?: string[];
}

type ExportPhase = "idle" | "checking" | "confirming" | "running";

export default function App() {
  const [lang, setLang] = useState<Lang>(() =>
    localStorage.getItem("bimplot.lang") === "en" ? "en" : "ru"
  );
  const [theme, setTheme] = useState<Theme>(() =>
    localStorage.getItem("bimplot.theme") === "light" ? "light" : "dark"
  );

  // Revit state
  const [targets, setTargets] = useState<LiveTarget[]>([]);
  const [activeTarget, setActiveTarget] = useState<string | null>(null);
  const [catalog, setCatalog] = useState<CatalogResponse | null>(null);
  const [loadingCatalog, setLoadingCatalog] = useState(false);
  const [connError, setConnError] = useState<string | null>(null);

  // Preset & form state
  const [presets, setPresets] = useState<ExportPreset[]>([]);
  const [preset, setPreset] = useState<ExportPreset>(makeDefaultPreset);
  const [savedSnapshot, setSavedSnapshot] = useState<string>(() =>
    serializeForDirtyCheck(makeDefaultPreset())
  );
  const [outDir, setOutDir] = useState<string>("");
  const [search, setSearch] = useState<string>("");
  const [selectedIds, setSelectedIds] = useState<Set<number>>(new Set());
  const lastClickedIdx = useRef<number | null>(null);
  const prevDocKeyRef = useRef<string | null>(null);

  // UI chrome state
  const [langMenuOpen, setLangMenuOpen] = useState(false);
  const [settingsMenuOpen, setSettingsMenuOpen] = useState(false);
  const [targetMenuOpen, setTargetMenuOpen] = useState(false);
  const [presetMenuOpen, setPresetMenuOpen] = useState(false);
  const [newPresetRowOpen, setNewPresetRowOpen] = useState(false);
  const [newPresetName, setNewPresetName] = useState("");
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("pdf");

  // Execution / feedback state
  const [exportPhase, setExportPhase] = useState<ExportPhase>("idle");
  const [stopping, setStopping] = useState(false);
  const [conflictPrompt, setConflictPrompt] = useState<ExportConflictsResult | null>(null);
  const [notice, setNotice] = useState<NoticeState | null>(null);
  const [reportExpanded, setReportExpanded] = useState(false);
  const [saveFlash, setSaveFlash] = useState(false);

  const exportPhaseRef = useRef<ExportPhase>("idle");
  const exportIdRef = useRef<string | null>(null);
  const exportStartedAtRef = useRef<number>(0);
  const cancelRequestedRef = useRef<boolean>(false);
  const conflictResolverRef = useRef<((choice: ConflictPolicy | "cancel") => void) | null>(null);
  const exportBtnRef = useRef<HTMLButtonElement | null>(null);
  const modalRef = useRef<HTMLDivElement | null>(null);
  const modalRenameBtnRef = useRef<HTMLButtonElement | null>(null);
  const modalCancelBtnRef = useRef<HTMLButtonElement | null>(null);
  const langRef = useRef<Lang>(lang);
  langRef.current = lang;

  const setExportPhaseSync = (next: ExportPhase) => {
    exportPhaseRef.current = next;
    setExportPhase(next);
  };

  const exportBusy = exportPhase !== "idle";
  const exportActive = exportPhase === "checking" || exportPhase === "running";

  // Self-update state
  const [appVersion, setAppVersion] = useState<string>("0.1.4");
  const [updatePhase, setUpdatePhase] = useState<
    "idle" | "checking" | "available" | "installing" | "restart"
  >("idle");
  const [latestVersion, setLatestVersion] = useState<string | null>(null);

  const tplInputRef = useRef<HTMLInputElement | null>(null);

  const dirty = useMemo(
    () => serializeForDirtyCheck(preset) !== savedSnapshot,
    [preset, savedSnapshot]
  );

  useEffect(() => {
    localStorage.setItem("bimplot.lang", lang);
  }, [lang]);

  useEffect(() => {
    localStorage.setItem("bimplot.theme", theme);
  }, [theme]);

  // Close open dropdowns on outside click / Escape
  useEffect(() => {
    const onDocClick = (e: MouseEvent) => {
      const el = e.target as HTMLElement | null;
      if (!el?.closest(".dd-wrap")) {
        setLangMenuOpen(false);
        setSettingsMenuOpen(false);
        setTargetMenuOpen(false);
        setPresetMenuOpen(false);
        setNewPresetRowOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setLangMenuOpen(false);
        setSettingsMenuOpen(false);
        setTargetMenuOpen(false);
        setPresetMenuOpen(false);
        setNewPresetRowOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDocClick);
      document.removeEventListener("keydown", onKey);
    };
  }, []);

  const resolveConflictPrompt = useCallback((choice: ConflictPolicy | "cancel") => {
    const resolver = conflictResolverRef.current;
    conflictResolverRef.current = null;
    setConflictPrompt(null);
    if (resolver) resolver(choice);
    requestAnimationFrame(() => {
      exportBtnRef.current?.focus();
    });
  }, []);

  // Conflict dialog accessibility: initial focus, Escape, and focus trap
  useEffect(() => {
    if (!conflictPrompt) return;
    const initialBtn = conflictPrompt.can_rename
      ? modalRenameBtnRef.current
      : modalCancelBtnRef.current;
    initialBtn?.focus();

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        resolveConflictPrompt("cancel");
        return;
      }
      if (e.key === "Tab") {
        const container = modalRef.current;
        if (!container) return;
        const focusables = Array.from(
          container.querySelectorAll<HTMLElement>(
            'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
          )
        );
        if (focusables.length === 0) {
          e.preventDefault();
          return;
        }
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        const active = document.activeElement as HTMLElement | null;
        if (e.shiftKey) {
          if (!active || !container.contains(active) || active === first) {
            e.preventDefault();
            last.focus();
          }
        } else if (!active || !container.contains(active) || active === last) {
          e.preventDefault();
          first.focus();
        }
      }
    };

    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [conflictPrompt, resolveConflictPrompt]);

  const refreshPresets = useCallback(async (docPath?: string | null, selectFirstIfEmpty = false) => {
    try {
      const list = await getPresets(docPath);
      setPresets(list);
      if (selectFirstIfEmpty && list.length > 0) {
        const first = list[0];
        setPreset(first);
        setSavedSnapshot(serializeForDirtyCheck(first));
        if (first.out_dir) setOutDir(first.out_dir);
      }
    } catch {
      // ignore non-critical preset read errors
    }
  }, []);

  const refreshConnection = useCallback(
    async (
      explicitTarget?: string | null,
      includeLinksOverride?: boolean,
      options?: { clearSelection?: boolean }
    ) => {
      setLoadingCatalog(true);
      setConnError(null);
      try {
        const live = await listTargets();
        setTargets(live);
        if (live.length === 0) {
          setCatalog(null);
          setActiveTarget(null);
          setConnError(null);
          prevDocKeyRef.current = null;
          setSelectedIds(new Set());
          lastClickedIdx.current = null;
          return;
        }
        let chosen = explicitTarget ?? activeTarget;
        if (!chosen || !live.some((x) => `pid:${x.meta.pid}` === chosen || x.meta.revit_version === chosen)) {
          chosen = `pid:${live[0].meta.pid}`;
        }
        setActiveTarget(chosen);

        const incLinks = includeLinksOverride ?? preset.naming.include_links;
        const cat = await getCatalog(chosen, incLinks);
        setCatalog(cat);

        const prevKey = prevDocKeyRef.current;
        const nextKey = documentKey(cat);
        prevDocKeyRef.current = nextKey;

        const allCatalogIds: number[] = [];
        for (const s of cat.sheets || []) allCatalogIds.push(s.id);
        for (const v of cat.views || []) allCatalogIds.push(v.id);
        for (const sc of cat.schedules || []) allCatalogIds.push(sc.id);

        const clearSelection = Boolean(options?.clearSelection);
        const docChanged = prevKey !== null && nextKey !== null && prevKey !== nextKey;
        if (clearSelection || docChanged) {
          lastClickedIdx.current = null;
        }

        setSelectedIds((prev) =>
          resolveSelectionAfterRefresh({
            prevDocKey: prevKey,
            nextDocKey: nextKey,
            prevSelected: prev,
            allCatalogIds,
            clearSelection,
          })
        );

        setOutDir((prev) => prev || "");
        const defOut = await getDefaultOutDir(cat.path);
        setOutDir((prev) => (prev ? prev : defOut));
        await refreshPresets(cat.path, false);
      } catch (err) {
        setConnError(err instanceof Error ? err.message : String(err));
      } finally {
        setLoadingCatalog(false);
      }
    },
    [activeTarget, preset.naming.include_links, refreshPresets]
  );

  // Initial startup load
  useEffect(() => {
    let mounted = true;
    (async () => {
      const [initTgt, ver] = await Promise.all([getInitialTarget(), getAppVersion()]);
      if (!mounted) return;
      setAppVersion(ver);
      await refreshPresets(null, true);
      await refreshConnection(initTgt);
      // Silent 24h-cached background update check (never interrupts offline users)
      try {
        const st = await checkUpdate(false);
        if (mounted && st.update_available && st.latest_version) {
          setLatestVersion(st.latest_version);
          setUpdatePhase("available");
        }
      } catch {
        // silent on background startup check
      }
    })();
    return () => {
      mounted = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Watch preset directories live (instant sync when AI agent writes a preset YAML!)
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    listenPresetsChanged(() => {
      void refreshPresets(catalog?.path, false);
      setNotice({ kind: "ok", text: t(lang, "status.presets_reloaded") });
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, [catalog?.path, lang, refreshPresets]);

  // Derived table rows for active scope
  const allScopeRows = useMemo<RowEntry[]>(() => {
    if (!catalog) return [];
    if (preset.scope === "sheets") {
      return (catalog.sheets || []).map((s) => ({
        id: s.id,
        kind: "sheet",
        code: s.number || "",
        name: s.name || "",
        paper: s.paper || "auto",
        section: s.section || "",
        revision: s.revision || s.current_revision || "",
        link: s.link || (s.is_linked ? s.source_doc || "" : ""),
      }));
    }
    if (preset.scope === "views") {
      return (catalog.views || []).map((v) => ({
        id: v.id,
        kind: "view",
        code: v.view_type || v.type || "",
        name: v.name || "",
        paper: v.scale ? `1:${v.scale}` : "",
        section: "",
        revision: "",
        link: v.link || (v.is_linked ? v.source_doc || "" : ""),
      }));
    }
    return (catalog.schedules || []).map((sc) => ({
      id: sc.id,
      kind: "schedule",
      code: sc.category || (sc.rows ? `${sc.rows}` : ""),
      name: sc.name || "",
      paper: sc.rows ? `${sc.rows}` : "",
      section: "",
      revision: "",
      link: sc.link || (sc.is_linked ? sc.source_doc || "" : ""),
    }));
  }, [catalog, preset.scope]);

  const filteredRows = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return allScopeRows;
    return allScopeRows.filter(
      (r) =>
        r.code.toLowerCase().includes(q) ||
        r.name.toLowerCase().includes(q) ||
        r.paper.toLowerCase().includes(q)
    );
  }, [allScopeRows, search]);

  const { primaryExt, primaryFmtLabel } = useMemo(() => {
    if (preset.scope === "schedules") {
      const first = preset.schedule_formats[0];
      if (!first) return { primaryExt: "", primaryFmtLabel: "" };
      const low = first.toLowerCase();
      return { primaryExt: `.${low}`, primaryFmtLabel: low.toUpperCase() };
    }
    const first = preset.formats[0];
    if (!first) return { primaryExt: "", primaryFmtLabel: "" };
    if (first === "png" || first === "jpg" || first === "tiff") {
      const ext = preset.images.format === "tiff" ? "tif" : preset.images.format;
      return { primaryExt: `.${ext}`, primaryFmtLabel: ext.toUpperCase() };
    }
    const low = first.toLowerCase();
    return { primaryExt: `.${low}`, primaryFmtLabel: low.toUpperCase() };
  }, [preset.scope, preset.formats, preset.schedule_formats, preset.images.format]);

  const namingContext = useMemo<NamingContext>(() => {
    const ctx: NamingContext = {
      format: primaryFmtLabel || undefined,
      document: catalog?.document,
    };
    if (catalog?.project_info) {
      ctx.projectNumber = catalog.project_info.project_number ?? "";
      ctx.projectName = catalog.project_info.project_name ?? "";
    }
    return ctx;
  }, [catalog?.document, catalog?.project_info, primaryFmtLabel]);

  // Exact filename previews & auto-renaming counts matching exporter rules
  const { selectedScopeIds, previewByRowKey, renamedRowKeys, renamedCount } = useMemo(() => {
    const rowKey = (r: RowEntry) => `${r.link}\0${r.id}`;
    const selectedRows: RowEntry[] = [];
    const selIds: number[] = [];

    for (const r of allScopeRows) {
      if (selectedIds.has(r.id)) {
        selectedRows.push(r);
        selIds.push(r.id);
      }
    }

    const previewMap = new Map<string, string>();
    const renamedKeys = new Set<string>();

    if (preset.scope === "schedules") {
      const singleXlsx = preset.schedules.single_workbook && primaryExt === ".xlsx";
      if (singleXlsx) {
        for (const r of allScopeRows) {
          previewMap.set(rowKey(r), "schedules.xlsx");
        }
        return {
          selectedScopeIds: selIds,
          previewByRowKey: previewMap,
          renamedRowKeys: renamedKeys,
          renamedCount: 0,
        };
      }

      const resolved = resolveScheduleNames(selectedRows);
      for (let i = 0; i < selectedRows.length; i++) {
        const rk = rowKey(selectedRows[i]);
        previewMap.set(rk, `${resolved.names[i]}${primaryExt}`);
        if (resolved.renamedIndices.has(i)) renamedKeys.add(rk);
      }
      for (const r of allScopeRows) {
        const rk = rowKey(r);
        if (!previewMap.has(rk)) {
          previewMap.set(rk, `${sanitizeScheduleName(r.name)}${primaryExt}`);
        }
      }
      return {
        selectedScopeIds: selIds,
        previewByRowKey: previewMap,
        renamedRowKeys: renamedKeys,
        renamedCount: resolved.renamedCount,
      };
    }

    const toNamingItem = (r: RowEntry): NamingItem => ({
      id: r.id,
      kind: r.kind === "sheet" ? "sheet" : "view",
      number: r.kind === "sheet" ? r.code : undefined,
      name: r.name,
      section: r.section,
      rev: r.revision,
      paper: r.kind === "sheet" ? (r.paper === "auto" ? "Auto" : r.paper) : undefined,
      link: r.link || undefined,
    });

    const tpl = preset.naming.template;
    const resolved = resolveFileNames(
      selectedRows.map(toNamingItem),
      tpl,
      preset.naming.transliterate,
      namingContext
    );

    for (let i = 0; i < selectedRows.length; i++) {
      const rk = rowKey(selectedRows[i]);
      previewMap.set(rk, `${resolved.names[i]}${primaryExt}`);
      if (resolved.renamedIndices.has(i)) renamedKeys.add(rk);
    }
    for (const r of allScopeRows) {
      const rk = rowKey(r);
      if (!previewMap.has(rk)) {
        const stem = renderItemStem(
          toNamingItem(r),
          tpl,
          preset.naming.transliterate,
          namingContext
        );
        previewMap.set(rk, `${stem}${primaryExt}`);
      }
    }

    return {
      selectedScopeIds: selIds,
      previewByRowKey: previewMap,
      renamedRowKeys: renamedKeys,
      renamedCount: resolved.renamedCount,
    };
  }, [
    allScopeRows,
    selectedIds,
    preset.scope,
    preset.schedules.single_workbook,
    preset.naming.template,
    preset.naming.transliterate,
    primaryExt,
    namingContext,
  ]);

  const allFilteredSelected =
    filteredRows.length > 0 && filteredRows.every((r) => selectedIds.has(r.id));

  const toggleAllFiltered = () => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (allFilteredSelected) {
        for (const r of filteredRows) next.delete(r.id);
      } else {
        for (const r of filteredRows) next.add(r.id);
      }
      return next;
    });
  };

  const toggleRow = (idx: number, id: number, shiftKey: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      const targetState = !next.has(id);
      if (shiftKey && lastClickedIdx.current !== null) {
        const start = Math.min(lastClickedIdx.current, idx);
        const end = Math.max(lastClickedIdx.current, idx);
        for (let i = start; i <= end; i++) {
          const rid = filteredRows[i]?.id;
          if (rid !== undefined) {
            if (targetState) next.add(rid);
            else next.delete(rid);
          }
        }
      } else if (targetState) {
        next.add(id);
      } else {
        next.delete(id);
      }
      return next;
    });
    lastClickedIdx.current = idx;
  };

  const updatePreset = (fn: (p: ExportPreset) => ExportPreset) => {
    setPreset((prev) => fn(prev));
    setNotice(null);
    setReportExpanded(false);
  };

  const toggleGraphicFormat = (fmt: string) => {
    updatePreset((p) => {
      const key = fmt === "img" ? p.images.format : fmt;
      const isImg = fmt === "img";
      const has = isImg
        ? p.formats.some((x) => x === "png" || x === "jpg" || x === "tiff")
        : p.formats.includes(key);
      const filtered = isImg
        ? p.formats.filter((x) => x !== "png" && x !== "jpg" && x !== "tiff")
        : p.formats.filter((x) => x !== key);
      const next = has ? filtered : [...filtered, key];
      return { ...p, formats: next };
    });
  };

  const toggleScheduleFormat = (fmt: string) => {
    updatePreset((p) => {
      const has = p.schedule_formats.includes(fmt);
      const next = has
        ? p.schedule_formats.filter((x) => x !== fmt)
        : [...p.schedule_formats, fmt];
      return { ...p, schedule_formats: next };
    });
  };

  const handleSelectScope = (scope: ScopeKind) => {
    if (exportBusy) return;
    updatePreset((p) => ({ ...p, scope }));
    lastClickedIdx.current = null;
    if (drawerOpen) {
      if (scope === "schedules") setSettingsTab("schedules");
      else if (settingsTab === "schedules") setSettingsTab("pdf");
    }
  };

  const handleApplyPreset = (chosen: ExportPreset) => {
    setPreset(chosen);
    setSavedSnapshot(serializeForDirtyCheck(chosen));
    if (chosen.out_dir) setOutDir(chosen.out_dir);
    setPresetMenuOpen(false);
    setNewPresetRowOpen(false);
    setNotice(null);
  };

  const handleSaveCurrentPreset = async () => {
    try {
      const saved = await savePreset({ ...preset, out_dir: outDir });
      setPreset(saved);
      setSavedSnapshot(serializeForDirtyCheck(saved));
      await refreshPresets(catalog?.path, false);
      setSaveFlash(true);
      setTimeout(() => setSaveFlash(false), 1100);
      setNotice({ kind: "ok", text: t(lang, "status.preset_saved", { name: saved.name }) });
    } catch (err) {
      setNotice({ kind: "err", text: err instanceof Error ? err.message : String(err) });
    }
    setPresetMenuOpen(false);
  };

  const handleSaveNewPreset = async () => {
    const cleanName = newPresetName.trim();
    if (!cleanName) return;
    try {
      const created: ExportPreset = {
        ...preset,
        id: "",
        name: cleanName,
        source_path: null,
        origin: "user",
        out_dir: outDir,
      };
      const saved = await savePreset(created);
      setPreset(saved);
      setSavedSnapshot(serializeForDirtyCheck(saved));
      setNewPresetName("");
      setNewPresetRowOpen(false);
      setPresetMenuOpen(false);
      await refreshPresets(catalog?.path, false);
      setNotice({ kind: "ok", text: t(lang, "status.preset_saved", { name: saved.name }) });
    } catch (err) {
      setNotice({ kind: "err", text: err instanceof Error ? err.message : String(err) });
    }
  };

  const handleImportPreset = async () => {
    setPresetMenuOpen(false);
    const file = await pickYamlToOpen();
    if (!file) return;
    try {
      const loaded = await importPresetFile(file);
      setPreset(loaded);
      setSavedSnapshot(serializeForDirtyCheck(loaded));
      if (loaded.out_dir) setOutDir(loaded.out_dir);
      await refreshPresets(catalog?.path, false);
      setNotice({ kind: "ok", text: t(lang, "status.preset_saved", { name: loaded.name }) });
    } catch (err) {
      setNotice({ kind: "err", text: err instanceof Error ? err.message : String(err) });
    }
  };

  const handleSharePreset = async () => {
    setPresetMenuOpen(false);
    const dest = await pickYamlToSave(preset.id || "preset");
    if (!dest) return;
    try {
      await exportPresetFile(preset, dest);
      setNotice({ kind: "ok", text: basename(dest) });
    } catch (err) {
      setNotice({ kind: "err", text: err instanceof Error ? err.message : String(err) });
    }
  };

  const handlePickOutDir = async () => {
    const picked = await pickFolder(outDir || undefined);
    if (picked) setOutDir(picked);
  };

  const handlePickIfcFile = async (
    field: "user_psets_file" | "param_mapping_file" | "class_mapping_file",
    titleKey: string
  ) => {
    const picked = await pickTxtFile(t(lang, titleKey));
    if (picked) {
      updatePreset((p) => ({ ...p, ifc: { ...p.ifc, [field]: picked } }));
    }
  };

  const insertToken = (tok: string) => {
    const inp = tplInputRef.current;
    const cur = preset.naming.template;
    if (!inp) {
      updatePreset((p) => ({ ...p, naming: { ...p.naming, template: `${cur}_${tok}` } }));
      return;
    }
    const s = inp.selectionStart ?? cur.length;
    const e = inp.selectionEnd ?? cur.length;
    const sep = s > 0 && cur[s - 1] !== "_" && cur[s - 1] !== "-" ? "_" : "";
    const next = cur.slice(0, s) + sep + tok + cur.slice(e);
    updatePreset((p) => ({ ...p, naming: { ...p.naming, template: next } }));
    requestAnimationFrame(() => {
      inp.focus();
      const pos = s + sep.length + tok.length;
      inp.setSelectionRange(pos, pos);
    });
  };

  const activeFormats =
    preset.scope === "schedules" ? preset.schedule_formats : preset.formats;

  const canExport =
    !exportBusy &&
    Boolean(catalog) &&
    selectedScopeIds.length > 0 &&
    activeFormats.length > 0;

  const activeTargetObj = useMemo(
    () => targets.find((x) => `pid:${x.meta.pid}` === activeTarget) ?? targets[0] ?? null,
    [targets, activeTarget]
  );

  const cancelBtnState = useMemo(
    () =>
      getCancelButtonState({
        scope: preset.scope,
        capabilities: activeTargetObj?.capabilities,
        stopping,
        elapsedMs: CANCEL_GUARD_MS,
      }),
    [preset.scope, activeTargetObj?.capabilities, stopping]
  );

  const handleCancelClick = () => {
    if (exportPhaseRef.current !== "checking" && exportPhaseRef.current !== "running") return;
    const elapsedMs = Date.now() - exportStartedAtRef.current;
    const state = getCancelButtonState({
      scope: preset.scope,
      capabilities: activeTargetObj?.capabilities,
      stopping,
      elapsedMs,
    });
    if (!state.canClick) return;
    cancelRequestedRef.current = true;
    setStopping(true);
    const id = exportIdRef.current;
    if (id) {
      void cancelExport(activeTarget, id).catch(() => {
        // Ignore pipe errors on cancel; the running export call will settle normally.
      });
    }
  };

  const handleExport = async () => {
    if (!canExport || exportPhaseRef.current !== "idle") return;
    setTargetMenuOpen(false);
    setPresetMenuOpen(false);
    setNewPresetRowOpen(false);

    const exportId = createExportId();
    exportIdRef.current = exportId;
    cancelRequestedRef.current = false;
    exportStartedAtRef.current = Date.now();
    setStopping(false);
    setExportPhaseSync("checking");
    setNotice(null);
    setReportExpanded(false);

    const expectedDoc: ExpectedDocument | null = catalog
      ? { title: catalog.document || "", path: catalog.path || "" }
      : null;

    let checkingConflicts = true;
    try {
      const targetDir = outDir || (await getDefaultOutDir(catalog?.path));
      if (!outDir) setOutDir(targetDir);

      if (cancelRequestedRef.current) {
        setNotice({
          kind: "neutral",
          text: t(langRef.current, "status.cancelled", { n: 0 }),
        });
        return;
      }

      const scheduleItems: ScheduleItemRef[] =
        preset.scope === "schedules"
          ? allScopeRows
              .filter((r) => selectedIds.has(r.id))
              .map((r) => ({ id: r.id, name: r.name }))
          : [];

      const conflicts = await checkExportConflicts({
        target: activeTarget,
        preset,
        outDir: targetDir,
        selectedIds: selectedScopeIds,
        expectedDocument: expectedDoc,
        exportId,
        scheduleItems,
      });
      checkingConflicts = false;

      if (cancelRequestedRef.current || conflicts.cancelled) {
        setNotice({
          kind: "neutral",
          text: t(langRef.current, "status.cancelled", { n: 0 }),
        });
        return;
      }

      let decision = chooseOnConflict({
        hasConflicts: conflicts.existing.length > 0,
        canRename: conflicts.can_rename,
      });

      if (decision === "prompt") {
        setExportPhaseSync("confirming");
        const userChoice = await new Promise<ConflictPolicy | "cancel">((resolve) => {
          conflictResolverRef.current = resolve;
          setConflictPrompt(conflicts);
        });
        conflictResolverRef.current = null;
        setConflictPrompt(null);

        decision = chooseOnConflict({
          hasConflicts: true,
          canRename: conflicts.can_rename,
          userChoice,
        });

        if (decision === "cancel" || decision === "prompt") {
          return;
        }
        // Reset the 600 ms guard so a fast click closing the dialog cannot cancel the export.
        exportStartedAtRef.current = Date.now();
      }

      if (decision === "cancel") {
        return;
      }
      const onConflict: ConflictPolicy = decision;

      setExportPhaseSync("running");
      const t0 = performance.now();

      let outcome: ReturnType<typeof classifyExportOutcome>;
      let sec: string;

      if (preset.scope === "schedules") {
        const res = await runSchedulesExport(
          activeTarget,
          preset,
          targetDir,
          selectedScopeIds,
          expectedDoc,
          onConflict,
          exportId
        );
        sec = ((performance.now() - t0) / 1000).toFixed(1);
        outcome = classifyExportOutcome(res);
      } else {
        const res = await runBatchExport(
          activeTarget,
          preset,
          targetDir,
          selectedScopeIds,
          expectedDoc,
          onConflict,
          exportId
        );
        sec = ((res.duration_ms ?? performance.now() - t0) / 1000).toFixed(1);
        outcome = classifyExportOutcome(res);
      }

      const curLang = langRef.current;
      if (outcome.status === "cancelled") {
        setNotice({
          kind: "neutral",
          text: t(curLang, "status.cancelled", { n: outcome.exportedCount }),
          openPath: outcome.openPath,
          failures: outcome.failures,
          notices: outcome.notices,
        });
      } else if (outcome.status === "success") {
        setNotice({
          kind: "ok",
          text: outcome.zipPath
            ? t(curLang, "status.done_zip", { n: outcome.exportedCount, sec })
            : t(curLang, "status.done", { n: outcome.exportedCount, sec }),
          openPath: outcome.openPath,
          failures: outcome.failures,
          notices: outcome.notices,
        });
      } else {
        let text: string;
        if (
          outcome.exportedCount === 0 &&
          outcome.failedCount === 0 &&
          !outcome.firstFailureMessage
        ) {
          text = t(curLang, "status.export_zero");
        } else if (outcome.firstFailureMessage) {
          text = t(curLang, "status.export_error_msg", {
            exported: outcome.exportedCount,
            failed: outcome.failedCount,
            msg: outcome.firstFailureMessage,
          });
        } else {
          text = t(curLang, "status.export_error", {
            exported: outcome.exportedCount,
            failed: outcome.failedCount,
          });
        }
        setNotice({
          kind: "err",
          text,
          openPath: outcome.openPath,
          failures: outcome.failures,
          notices: outcome.notices,
        });

        if (
          outcome.status === "failure" &&
          outcome.firstFailureMessage &&
          isDocumentChangedError(outcome.firstFailureMessage)
        ) {
          void refreshConnection(activeTarget, undefined, { clearSelection: true });
        }
      }
    } catch (err) {
      if (cancelRequestedRef.current && checkingConflicts) {
        setNotice({
          kind: "neutral",
          text: t(langRef.current, "status.cancelled", { n: 0 }),
        });
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      setNotice({ kind: "err", text: msg });
      if (isDocumentChangedError(msg)) {
        void refreshConnection(activeTarget, undefined, { clearSelection: true });
      }
    } finally {
      exportIdRef.current = null;
      cancelRequestedRef.current = false;
      setStopping(false);
      setExportPhaseSync("idle");
    }
  };

  const formatUpdateErrorNotice = (raw: string, action: "check" | "install"): NoticeState => {
    const kind = classifyUpdateError(raw);
    if (kind === "no_release") {
      return { kind: "neutral", text: t(lang, "upd.no_release", { ver: appVersion }) };
    }
    const keyMap = {
      unavailable: "upd.err_unavailable",
      rate_limit: "upd.err_rate_limit",
      network: "upd.err_network",
      checksum: "upd.err_checksum",
      unknown: action === "install" ? "upd.err_install" : "upd.err_generic",
    } as const;
    return {
      kind: "err",
      text: t(lang, keyMap[kind]),
      notices: raw.trim() ? [raw.trim()] : undefined,
    };
  };

  const handleCheckUpdateManual = async () => {
    if (updatePhase === "checking" || updatePhase === "installing") return;
    setUpdatePhase("checking");
    try {
      const st = await checkUpdate(true);
      if (st.update_available && st.latest_version) {
        setLatestVersion(st.latest_version);
        setUpdatePhase("available");
      } else if (st.error) {
        setUpdatePhase("idle");
        setNotice(formatUpdateErrorNotice(st.error, "check"));
      } else {
        setUpdatePhase("idle");
        setNotice({
          kind: "neutral",
          text: t(lang, "upd.up_to_date", { ver: st.current_version }),
        });
      }
    } catch (err) {
      setUpdatePhase("idle");
      const raw = err instanceof Error ? err.message : String(err);
      setNotice(formatUpdateErrorNotice(raw, "check"));
    }
  };

  const handleInstallUpdate = async () => {
    if (updatePhase === "installing") return;
    setUpdatePhase("installing");
    setNotice(null);
    try {
      const res = await installUpdate(latestVersion);
      if (res.already_up_to_date) {
        setUpdatePhase("idle");
        setNotice({
          kind: "neutral",
          text: t(lang, "upd.up_to_date", { ver: res.installed_version }),
        });
      } else {
        setLatestVersion(res.installed_version);
        setUpdatePhase("restart");
        if (res.revit_pending.length > 0) {
          setNotice({
            kind: "ok",
            text: t(lang, "upd.done_revit_pending", {
              ver: res.installed_version,
              years: res.revit_pending.join(", "),
            }),
          });
        } else {
          setNotice({
            kind: "ok",
            text: t(lang, "upd.done", { ver: res.installed_version }),
          });
        }
      }
    } catch (err) {
      setUpdatePhase("available");
      const raw = err instanceof Error ? err.message : String(err);
      setNotice(formatUpdateErrorNotice(raw, "install"));
    }
  };

  const handleRestartAfterUpdate = async () => {
    try {
      await restartApp(activeTarget);
    } catch (err) {
      setNotice({ kind: "err", text: err instanceof Error ? err.message : String(err) });
    }
  };

  const handleOpenPresetsFolder = async () => {
    setSettingsMenuOpen(false);
    try {
      const dirs = await getPresetDirs(catalog?.path);
      if (dirs.length > 0) {
        await openOutputFolder(dirs[0]);
      }
    } catch (err) {
      setNotice({ kind: "err", text: err instanceof Error ? err.message : String(err) });
    }
  };

  const handleTitlebarMouseDown = (e: React.MouseEvent<HTMLElement>) => {
    if (e.button !== 0) return;
    const el = e.target as HTMLElement;
    if (el.closest("button, input, select, .dd-wrap")) return;
    void windowStartDragging();
  };

  const docDisplay = catalog?.document
    ? catalog.document
    : activeTargetObj?.live_active_document
    ? activeTargetObj.live_active_document
    : t(lang, "title.no_revit");

  const hasImg = preset.formats.some((x) => x === "png" || x === "jpg" || x === "tiff");
  const hasPdf = preset.formats.includes("pdf");
  const hasXlsx = preset.schedule_formats.includes("xlsx");

  const paperCellText = (row: RowEntry): { text: string; manual: boolean } => {
    if (preset.scope !== "sheets") return { text: row.paper, manual: false };
    if (preset.pdf.paper_mode === "manual") {
      const icon = preset.pdf.orientation === "portrait" ? "▯" : "▭";
      return { text: `${preset.pdf.paper_format} ${icon}`, manual: true };
    }
    return { text: row.paper || "auto", manual: false };
  };

  const statusLine = useMemo(() => {
    if (exportActive) {
      if (stopping) {
        return { kind: "muted" as const, text: t(lang, "status.stopping") };
      }
      if (exportPhase === "checking") {
        return { kind: "muted" as const, text: t(lang, "status.checking") };
      }
      return { kind: "muted" as const, text: t(lang, "action.exporting") };
    }
    if (notice) return notice;
    if (connError) return { kind: "err" as const, text: connError };
    if (activeFormats.length === 0) {
      return { kind: "err" as const, text: t(lang, "status.choose_fmt") };
    }
    const key =
      preset.scope === "sheets"
        ? "status.selected_sheets"
        : preset.scope === "views"
        ? "status.selected_views"
        : "status.selected_schedules";
    const selectedText = t(lang, key, { n: selectedScopeIds.length, total: allScopeRows.length });
    if (renamedCount > 0) {
      return {
        kind: "muted" as const,
        text: t(lang, "status.renamed_hint", { selected: selectedText, n: renamedCount }),
      };
    }
    return {
      kind: "muted" as const,
      text: selectedText,
    };
  }, [
    exportActive,
    stopping,
    exportPhase,
    notice,
    connError,
    activeFormats.length,
    lang,
    preset.scope,
    selectedScopeIds.length,
    allScopeRows.length,
    renamedCount,
  ]);

  const noticeFailures = notice?.failures ?? [];
  const noticeItems = notice?.notices ?? [];
  const detailsCount = noticeFailures.length + noticeItems.length;
  const hasReportDetails = detailsCount > 0;

  return (
    <div className={`win ${theme === "light" ? "theme-light" : ""}`}>
      {/* 1. Calm Frameless Titlebar */}
      <header className="titlebar" onMouseDown={handleTitlebarMouseDown}>
        <div className="tb-left">
          <span className="win-title">{t(lang, "win.title")}</span>
        </div>

        <div className="tb-right">
          {targets.length > 1 ? (
            <div className={`dd-wrap ${targetMenuOpen ? "open" : ""}`}>
              <button
                type="button"
                className="doc-btn"
                disabled={exportBusy}
                onClick={() => setTargetMenuOpen((o) => !o)}
                title={docDisplay}
              >
                <span>{docDisplay}</span>
                <ChevronDown className="chev" />
              </button>
              {targetMenuOpen && (
                <div className="dd-menu">
                  {targets.map((tgt) => {
                    const key = `pid:${tgt.meta.pid}`;
                    const label = `${tgt.meta.revit_version ?? "Revit"} · ${
                      tgt.live_active_document || `PID ${tgt.meta.pid}`
                    }`;
                    return (
                      <button
                        key={key}
                        type="button"
                        className={`dd-item ${activeTarget === key ? "active" : ""}`}
                        onClick={() => {
                          setTargetMenuOpen(false);
                          prevDocKeyRef.current = null;
                          setSelectedIds(new Set());
                          void refreshConnection(key);
                        }}
                      >
                        <span className="dd-item-left">
                          <span>{label}</span>
                        </span>
                        <span className="dd-dot" />
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          ) : (
            <span className="doc-name" title={docDisplay}>
              {docDisplay}
            </span>
          )}

          <button
            type="button"
            className="icon-btn"
            disabled={exportBusy}
            title={t(lang, "title.refresh")}
            onClick={() => void refreshConnection()}
          >
            <RefreshCw size={13} strokeWidth={1.6} className={loadingCatalog ? "spin" : ""} />
          </button>

          <span className="tb-div" />

          {/* Exact {arch++} Language Switcher (文A ▾) */}
          <div className={`dd-wrap ${langMenuOpen ? "open" : ""}`}>
            <button
              type="button"
              className="util-btn"
              title={t(lang, "title.lang")}
              onClick={() => {
                setSettingsMenuOpen(false);
                setLangMenuOpen((o) => !o);
              }}
            >
              <svg
                width="14"
                height="14"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.55"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M5 7h7M8.5 5v2M11 7c-.8 3.2-2.7 5.5-5.5 7.2M6.8 10.2c1.2 1.4 2.7 2.5 4.4 3.2" />
                <path d="M13 19l3.8-9.5L20.5 19M14.3 16.2h5" />
              </svg>
              <ChevronDown className="chev" />
            </button>
            {langMenuOpen && (
              <div className="dd-menu compact">
                <button
                  type="button"
                  className={`dd-item ${lang === "ru" ? "active" : ""}`}
                  onClick={() => {
                    setLang("ru");
                    setLangMenuOpen(false);
                  }}
                >
                  <span>Русский</span>
                  <span className="dd-dot" />
                </button>
                <button
                  type="button"
                  className={`dd-item ${lang === "en" ? "active" : ""}`}
                  onClick={() => {
                    setLang("en");
                    setLangMenuOpen(false);
                  }}
                >
                  <span>English</span>
                  <span className="dd-dot" />
                </button>
              </div>
            )}
          </div>

          <button
            type="button"
            className="util-btn"
            title={t(lang, "title.theme")}
            onClick={() => setTheme((prev) => (prev === "dark" ? "light" : "dark"))}
          >
            {theme === "dark" ? <Sun size={14} strokeWidth={1.6} /> : <Moon size={14} strokeWidth={1.6} />}
          </button>

          {/* Settings & Updates Menu */}
          <div className={`dd-wrap ${settingsMenuOpen ? "open" : ""}`}>
            <button
              type="button"
              className="util-btn settings-btn"
              title={t(lang, "title.settings")}
              aria-label={t(lang, "title.settings")}
              onClick={() => {
                setLangMenuOpen(false);
                setSettingsMenuOpen((o) => !o);
              }}
            >
              <Settings size={14} strokeWidth={1.6} />
              {(updatePhase === "available" || updatePhase === "restart") && (
                <span className="settings-dot" aria-hidden="true" />
              )}
            </button>
            {settingsMenuOpen && (
              <div className="dd-menu settings-menu">
                <button
                  type="button"
                  className="dd-item"
                  onClick={() => void handleOpenPresetsFolder()}
                >
                  <span className="dd-item-left">
                    <FolderOpen size={12.5} strokeWidth={1.6} />
                    <span>{t(lang, "menu.presets_folder")}</span>
                  </span>
                </button>

                <div className="dd-sep" />

                <div className="dd-sec-row">
                  <span className="dd-sec-label">{t(lang, "menu.updates")}</span>
                  <span className="dd-ver">v{appVersion}</span>
                </div>

                {updatePhase === "restart" ? (
                  <button
                    type="button"
                    className="dd-item dd-upd-ready"
                    title={t(lang, "upd.restart_tip")}
                    onClick={() => {
                      setSettingsMenuOpen(false);
                      void handleRestartAfterUpdate();
                    }}
                  >
                    <span className="dd-item-left">
                      <RotateCw size={12.5} strokeWidth={1.7} />
                      <span>{t(lang, "upd.restart")}</span>
                    </span>
                    {latestVersion && <span className="dd-tag">v{latestVersion}</span>}
                  </button>
                ) : updatePhase === "available" && latestVersion ? (
                  <button
                    type="button"
                    className="dd-item dd-upd-avail"
                    title={t(lang, "upd.available_tip", { ver: latestVersion })}
                    onClick={() => void handleInstallUpdate()}
                  >
                    <span className="dd-item-left">
                      <ArrowUp size={12.5} strokeWidth={1.8} />
                      <span>{t(lang, "upd.install_ver", { ver: latestVersion })}</span>
                    </span>
                  </button>
                ) : updatePhase === "installing" ? (
                  <button type="button" className="dd-item" disabled>
                    <span className="dd-item-left">
                      <RefreshCw size={12.5} strokeWidth={1.7} className="spin" />
                      <span>{t(lang, "upd.updating")}</span>
                    </span>
                  </button>
                ) : (
                  <button
                    type="button"
                    className="dd-item"
                    disabled={updatePhase === "checking"}
                    onClick={() => void handleCheckUpdateManual()}
                  >
                    <span className="dd-item-left">
                      <RefreshCw
                        size={12.5}
                        strokeWidth={1.6}
                        className={updatePhase === "checking" ? "spin" : ""}
                      />
                      <span>
                        {updatePhase === "checking"
                          ? t(lang, "upd.checking")
                          : t(lang, "upd.check_tip")}
                      </span>
                    </span>
                  </button>
                )}
              </div>
            )}
          </div>

          <span className="tb-div" />

          <button
            type="button"
            className="icon-btn"
            title={t(lang, "title.minimize")}
            onClick={() => void windowMinimize()}
          >
            <Minus size={13} strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className="icon-btn close"
            title={t(lang, "title.close")}
            onClick={() => void windowClose()}
          >
            <X size={13} strokeWidth={1.7} />
          </button>
        </div>
      </header>

      {/* 2. Top Bar: Scope Tabs + Search + Presets */}
      <div className="top-bar">
        <div className="scope-tabs">
          <button
            type="button"
            className={`scope-btn ${preset.scope === "sheets" ? "active" : ""}`}
            disabled={exportBusy}
            onClick={() => handleSelectScope("sheets")}
          >
            {t(lang, "tab.sheets")}
            <span className="scope-cnt">{catalog?.sheets?.length ?? 0}</span>
          </button>
          <button
            type="button"
            className={`scope-btn ${preset.scope === "views" ? "active" : ""}`}
            disabled={exportBusy}
            onClick={() => handleSelectScope("views")}
          >
            {t(lang, "tab.views")}
            <span className="scope-cnt">{catalog?.views?.length ?? 0}</span>
          </button>
          <button
            type="button"
            className={`scope-btn ${preset.scope === "schedules" ? "active" : ""}`}
            disabled={exportBusy}
            onClick={() => handleSelectScope("schedules")}
          >
            {t(lang, "tab.schedules")}
            <span className="scope-cnt">{catalog?.schedules?.length ?? 0}</span>
          </button>
        </div>

        <div className="bar-right">
          <div className="search-wrap">
            <Search size={13} strokeWidth={1.6} className="search-ico" />
            <input
              type="text"
              className="search-input"
              placeholder={t(lang, "search.placeholder")}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
          </div>

          <div className={`dd-wrap ${presetMenuOpen ? "open" : ""}`}>
            <button
              type="button"
              className="preset-btn"
              disabled={exportBusy}
              onClick={() => setPresetMenuOpen((o) => !o)}
              title={preset.source_path ?? preset.name}
            >
              <Layers size={13} strokeWidth={1.6} className="ico" />
              <span className="p-label">{preset.name}</span>
              {dirty && <span className="dirty-mark">*</span>}
              <ChevronDown className="chev" />
            </button>

            {presetMenuOpen && (
              <div className="dd-menu">
                {presets.map((p) => (
                  <button
                    key={`${p.id}-${p.source_path ?? ""}`}
                    type="button"
                    className={`dd-item ${p.id === preset.id ? "active" : ""}`}
                    onClick={() => handleApplyPreset(p)}
                  >
                    <span className="dd-item-left">
                      <span>{p.name}</span>
                      {p.origin === "project" && (
                        <span className="dd-tag">{t(lang, "preset.project_tag")}</span>
                      )}
                    </span>
                    <span className="dd-dot" />
                  </button>
                ))}

                <div className="dd-sep" />

                <button type="button" className="dd-item" onClick={() => void handleSaveCurrentPreset()}>
                  <span className="dd-item-left">
                    <Save size={12.5} strokeWidth={1.6} />
                    <span>{t(lang, "preset.save")}</span>
                  </span>
                </button>

                <button
                  type="button"
                  className="dd-item"
                  onClick={() => setNewPresetRowOpen((o) => !o)}
                >
                  <span className="dd-item-left">
                    <Plus size={12.5} strokeWidth={1.6} />
                    <span>{t(lang, "preset.save_as")}</span>
                  </span>
                </button>

                {newPresetRowOpen && (
                  <div className="dd-new-row">
                    <input
                      type="text"
                      className="dd-new-input"
                      placeholder={t(lang, "preset.new_placeholder")}
                      value={newPresetName}
                      autoFocus
                      onChange={(e) => setNewPresetName(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") void handleSaveNewPreset();
                      }}
                    />
                    <button
                      type="button"
                      className="mini-action"
                      onClick={() => void handleSaveNewPreset()}
                    >
                      OK
                    </button>
                  </div>
                )}

                <button type="button" className="dd-item" onClick={() => void handleImportPreset()}>
                  <span className="dd-item-left">
                    <FolderOpen size={12.5} strokeWidth={1.6} />
                    <span>{t(lang, "preset.load")}</span>
                  </span>
                </button>

                <button type="button" className="dd-item" onClick={() => void handleSharePreset()}>
                  <span className="dd-item-left">
                    <Share2 size={12.5} strokeWidth={1.6} />
                    <span>{t(lang, "preset.share")}</span>
                  </span>
                </button>
              </div>
            )}
          </div>

          <button
            type="button"
            className={`icon-box ${dirty ? "dirty" : ""}`}
            title={saveFlash ? t(lang, "preset.saved") : t(lang, "preset.save")}
            onClick={() => void handleSaveCurrentPreset()}
          >
            {saveFlash ? <Check size={13.5} strokeWidth={1.8} /> : <Save size={13.5} strokeWidth={1.6} />}
          </button>
        </div>
      </div>

      {/* 3. Scrollable Table */}
      <div className="table-wrap">
        {loadingCatalog && !catalog ? (
          <div className="empty-state">{t(lang, "empty.loading")}</div>
        ) : !catalog ? (
          <div className="empty-state">
            <span>{connError ? t(lang, "empty.catalog_err") : t(lang, "empty.no_revit")}</span>
            <button
              type="button"
              className="mini-action"
              onClick={() => void refreshConnection()}
            >
              {t(lang, "title.refresh")}
            </button>
          </div>
        ) : filteredRows.length === 0 ? (
          <div className="empty-state">{t(lang, "empty.no_items")}</div>
        ) : (
          <table>
            <thead>
              <tr>
                <th>
                  <input
                    type="checkbox"
                    checked={allFilteredSelected}
                    onChange={toggleAllFiltered}
                  />
                </th>
                <th>
                  {preset.scope === "sheets"
                    ? t(lang, "th.num")
                    : preset.scope === "views"
                    ? t(lang, "th.type")
                    : t(lang, "th.category")}
                </th>
                <th>{t(lang, "th.name")}</th>
                {preset.scope === "sheets" && <th>{t(lang, "th.paper")}</th>}
                <th>{t(lang, "th.file")}</th>
              </tr>
            </thead>
            <tbody>
              {filteredRows.map((row, idx) => {
                const checked = selectedIds.has(row.id);
                const rk = `${row.link}\0${row.id}`;
                const fname = previewByRowKey.get(rk) ?? "";
                const isRenamed = checked && renamedRowKeys.has(rk);
                const paper = paperCellText(row);
                return (
                  <tr
                    key={rk}
                    className={selectedScopeIds.length > 0 && !checked ? "dim" : ""}
                    onClick={(e) => {
                      if ((e.target as HTMLElement).tagName === "INPUT") return;
                      toggleRow(idx, row.id, e.shiftKey);
                    }}
                  >
                    <td>
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleRow(idx, row.id, false)}
                      />
                    </td>
                    <td className="col-num">{row.code || "—"}</td>
                    <td className="col-name" title={row.name}>
                      {row.name}
                    </td>
                    {preset.scope === "sheets" && (
                      <td className={`col-paper ${paper.manual ? "manual" : ""}`}>{paper.text}</td>
                    )}
                    <td
                      className={`col-file ${isRenamed ? "renamed" : ""}`}
                      title={isRenamed ? `${fname} — ${t(lang, "report.renamed_tip")}` : fname}
                    >
                      {fname}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* 4. Context-Aware Format Strip */}
      <div className="export-strip">
        <div className="strip-group">
          {preset.scope !== "schedules" ? (
            <>
              <div className="seg-group">
                <button
                  type="button"
                  className={`seg-btn ${hasPdf ? "active" : ""}`}
                  onClick={() => toggleGraphicFormat("pdf")}
                >
                  PDF
                </button>
                <button
                  type="button"
                  className={`seg-btn ${preset.formats.includes("dwg") ? "active" : ""}`}
                  onClick={() => toggleGraphicFormat("dwg")}
                >
                  DWG
                </button>
                <button
                  type="button"
                  className={`seg-btn ${preset.formats.includes("ifc") ? "active" : ""}`}
                  onClick={() => toggleGraphicFormat("ifc")}
                >
                  IFC
                </button>
                <button
                  type="button"
                  className={`seg-btn ${hasImg ? "active" : ""}`}
                  onClick={() => toggleGraphicFormat("img")}
                >
                  {preset.images.format.toUpperCase()}
                </button>
              </div>

              {hasPdf && (
                <label className="chk-inline">
                  <input
                    type="checkbox"
                    checked={preset.pdf.combine}
                    onChange={(e) =>
                      updatePreset((p) => ({
                        ...p,
                        pdf: { ...p.pdf, combine: e.target.checked },
                      }))
                    }
                  />
                  <span>{t(lang, "opt.combine")}</span>
                </label>
              )}
            </>
          ) : (
            <>
              <div className="seg-group">
                {(["xlsx", "csv", "txt", "md"] as const).map((fmt) => (
                  <button
                    key={fmt}
                    type="button"
                    className={`seg-btn ${preset.schedule_formats.includes(fmt) ? "active" : ""}`}
                    onClick={() => toggleScheduleFormat(fmt)}
                  >
                    {fmt.toUpperCase()}
                  </button>
                ))}
              </div>

              {hasXlsx && (
                <label className="chk-inline">
                  <input
                    type="checkbox"
                    checked={preset.schedules.single_workbook}
                    onChange={(e) =>
                      updatePreset((p) => ({
                        ...p,
                        schedules: { ...p.schedules, single_workbook: e.target.checked },
                      }))
                    }
                  />
                  <span>{t(lang, "opt.single_xlsx")}</span>
                </label>
              )}
            </>
          )}

          <label className="chk-inline">
            <input
              type="checkbox"
              checked={preset.folder_by_format}
              onChange={(e) =>
                updatePreset((p) => ({ ...p, folder_by_format: e.target.checked }))
              }
            />
            <span>{t(lang, "opt.folders")}</span>
          </label>

          <label className="chk-inline">
            <input
              type="checkbox"
              checked={preset.zip}
              onChange={(e) => updatePreset((p) => ({ ...p, zip: e.target.checked }))}
            />
            <span>{t(lang, "opt.zip")}</span>
          </label>
        </div>

        <button
          type="button"
          className={`icon-box ${drawerOpen ? "active" : ""}`}
          title={t(lang, "opt.settings_tip")}
          onClick={() => {
            setDrawerOpen((open) => {
              const next = !open;
              if (next && preset.scope === "schedules") setSettingsTab("schedules");
              return next;
            });
          }}
        >
          <SlidersHorizontal size={13.5} strokeWidth={1.6} />
        </button>
      </div>

      {/* 5. Expandable Settings Drawer (Universal, Zero Hardcoded Regional Presets) */}
      {drawerOpen && (
        <div className="adv-drawer">
          <div className="adv-head">
            <div className="adv-tabs">
              {(["pdf", "dwg", "ifc", "images", "schedules", "naming"] as SettingsTab[]).map(
                (tab) => (
                  <button
                    key={tab}
                    type="button"
                    className={`adv-tab ${settingsTab === tab ? "active" : ""}`}
                    onClick={() => setSettingsTab(tab)}
                  >
                    {t(lang, `adv.${tab}`)}
                  </button>
                )
              )}
            </div>
          </div>

          <div className="adv-body">
            {settingsTab === "pdf" && (
              <>
                <div className="adv-row">
                  <span className="field">
                    <span>{t(lang, "pdf.paper")}</span>
                    <div className="seg-group sm">
                      <button
                        type="button"
                        className={`seg-btn ${preset.pdf.paper_mode === "auto" ? "active" : ""}`}
                        onClick={() =>
                          updatePreset((p) => ({
                            ...p,
                            pdf: { ...p.pdf, paper_mode: "auto" },
                          }))
                        }
                      >
                        {t(lang, "pdf.auto")}
                      </button>
                      <button
                        type="button"
                        className={`seg-btn ${preset.pdf.paper_mode === "manual" ? "active" : ""}`}
                        onClick={() =>
                          updatePreset((p) => ({
                            ...p,
                            pdf: { ...p.pdf, paper_mode: "manual" },
                          }))
                        }
                      >
                        {t(lang, "pdf.manual")}
                      </button>
                    </div>
                  </span>

                  {preset.pdf.paper_mode === "manual" && (
                    <>
                      <select
                        className="select-box"
                        value={preset.pdf.paper_format}
                        onChange={(e) =>
                          updatePreset((p) => ({
                            ...p,
                            pdf: { ...p.pdf, paper_format: e.target.value },
                          }))
                        }
                      >
                        {["A0", "A1", "A2", "A3", "A4"].map((f) => (
                          <option key={f} value={f}>
                            {f}
                          </option>
                        ))}
                      </select>
                      <div className="seg-group sm">
                        <button
                          type="button"
                          className={`seg-btn ${
                            preset.pdf.orientation !== "portrait" ? "active" : ""
                          }`}
                          onClick={() =>
                            updatePreset((p) => ({
                              ...p,
                              pdf: { ...p.pdf, orientation: "landscape" },
                            }))
                          }
                        >
                          {t(lang, "pdf.landscape")}
                        </button>
                        <button
                          type="button"
                          className={`seg-btn ${
                            preset.pdf.orientation === "portrait" ? "active" : ""
                          }`}
                          onClick={() =>
                            updatePreset((p) => ({
                              ...p,
                              pdf: { ...p.pdf, orientation: "portrait" },
                            }))
                          }
                        >
                          {t(lang, "pdf.portrait")}
                        </button>
                      </div>
                    </>
                  )}
                </div>

                <div className="adv-row">
                  <span className="field">
                    <span>{t(lang, "pdf.zoom")}</span>
                    <div className="seg-group sm">
                      <button
                        type="button"
                        className={`seg-btn ${preset.pdf.zoom === "100" ? "active" : ""}`}
                        onClick={() =>
                          updatePreset((p) => ({ ...p, pdf: { ...p.pdf, zoom: "100" } }))
                        }
                      >
                        100%
                      </button>
                      <button
                        type="button"
                        className={`seg-btn ${preset.pdf.zoom === "fit" ? "active" : ""}`}
                        onClick={() =>
                          updatePreset((p) => ({ ...p, pdf: { ...p.pdf, zoom: "fit" } }))
                        }
                      >
                        {t(lang, "pdf.zoom_fit")}
                      </button>
                    </div>
                  </span>

                  <span className="field">
                    <span>{t(lang, "pdf.placement")}</span>
                    <div className="seg-group sm">
                      <button
                        type="button"
                        className={`seg-btn ${preset.pdf.placement === "center" ? "active" : ""}`}
                        onClick={() =>
                          updatePreset((p) => ({ ...p, pdf: { ...p.pdf, placement: "center" } }))
                        }
                      >
                        {t(lang, "pdf.center")}
                      </button>
                      <button
                        type="button"
                        className={`seg-btn ${preset.pdf.placement === "offset" ? "active" : ""}`}
                        onClick={() =>
                          updatePreset((p) => ({ ...p, pdf: { ...p.pdf, placement: "offset" } }))
                        }
                      >
                        {t(lang, "pdf.offset")}
                      </button>
                    </div>
                  </span>

                  <span className="field">
                    <span>{t(lang, "pdf.color")}</span>
                    <select
                      className="select-box"
                      value={preset.pdf.color}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          pdf: {
                            ...p.pdf,
                            color: e.target.value as ExportPreset["pdf"]["color"],
                          },
                        }))
                      }
                    >
                      <option value="color">{t(lang, "pdf.color_color")}</option>
                      <option value="grayscale">{t(lang, "pdf.color_gray")}</option>
                      <option value="bw">{t(lang, "pdf.color_bw")}</option>
                    </select>
                  </span>

                  <div className="seg-group sm">
                    <button
                      type="button"
                      className={`seg-btn ${preset.pdf.vector ? "active" : ""}`}
                      onClick={() =>
                        updatePreset((p) => ({ ...p, pdf: { ...p.pdf, vector: true } }))
                      }
                    >
                      {t(lang, "pdf.vector")}
                    </button>
                    <button
                      type="button"
                      className={`seg-btn ${!preset.pdf.vector ? "active" : ""}`}
                      onClick={() =>
                        updatePreset((p) => ({ ...p, pdf: { ...p.pdf, vector: false } }))
                      }
                    >
                      {t(lang, "pdf.raster")}
                    </button>
                  </div>

                  <select
                    className="select-box"
                    value={preset.pdf.raster_dpi}
                    onChange={(e) =>
                      updatePreset((p) => ({
                        ...p,
                        pdf: { ...p.pdf, raster_dpi: Number(e.target.value) },
                      }))
                    }
                  >
                    <option value={150}>150 DPI</option>
                    <option value={300}>300 DPI</option>
                    <option value={600}>600 DPI</option>
                  </select>
                </div>

                <div className="adv-row">
                  {(
                    [
                      ["hide_crop", "pdf.hide_crop"],
                      ["hide_ref_planes", "pdf.hide_ref"],
                      ["hide_scope_boxes", "pdf.hide_scope"],
                      ["hide_unreferenced_tags", "pdf.hide_tags"],
                    ] as const
                  ).map(([field, label]) => (
                    <label key={field} className="chk-inline">
                      <input
                        type="checkbox"
                        checked={preset.pdf[field]}
                        onChange={(e) =>
                          updatePreset((p) => ({
                            ...p,
                            pdf: { ...p.pdf, [field]: e.target.checked },
                          }))
                        }
                      />
                      <span>{t(lang, label)}</span>
                    </label>
                  ))}
                </div>
              </>
            )}

            {settingsTab === "dwg" && (
              <>
                <div className="adv-row">
                  <span className="field">
                    <span>{t(lang, "dwg.setup")}</span>
                    <select
                      className="select-box"
                      value={preset.dwg.setup}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          dwg: { ...p.dwg, setup: e.target.value },
                        }))
                      }
                    >
                      <option value="">{t(lang, "dwg.setup_default")}</option>
                      {(catalog?.dwg_setups || []).map((s) => (
                        <option key={s} value={s}>
                          {s}
                        </option>
                      ))}
                    </select>
                  </span>

                  <span className="field">
                    <span>AutoCAD</span>
                    <select
                      className="select-box"
                      value={preset.dwg.version}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          dwg: { ...p.dwg, version: e.target.value },
                        }))
                      }
                    >
                      <option value="2018">2018</option>
                      <option value="2013">2013</option>
                      <option value="2010">2010</option>
                      <option value="2007">2007</option>
                    </select>
                  </span>

                  <span className="field">
                    <span>{t(lang, "dwg.coords")}</span>
                    <div className="seg-group sm">
                      <button
                        type="button"
                        className={`seg-btn ${preset.dwg.coordinates === "shared" ? "active" : ""}`}
                        onClick={() =>
                          updatePreset((p) => ({
                            ...p,
                            dwg: { ...p.dwg, coordinates: "shared" },
                          }))
                        }
                      >
                        {t(lang, "dwg.shared")}
                      </button>
                      <button
                        type="button"
                        className={`seg-btn ${
                          preset.dwg.coordinates === "internal" ? "active" : ""
                        }`}
                        onClick={() =>
                          updatePreset((p) => ({
                            ...p,
                            dwg: { ...p.dwg, coordinates: "internal" },
                          }))
                        }
                      >
                        {t(lang, "dwg.internal")}
                      </button>
                    </div>
                  </span>
                </div>

                <div className="adv-row">
                  <label className="chk-inline">
                    <input
                      type="checkbox"
                      checked={preset.dwg.merged_views}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          dwg: { ...p.dwg, merged_views: e.target.checked },
                        }))
                      }
                    />
                    <span>{t(lang, "dwg.merged")}</span>
                  </label>

                  <label className="chk-inline">
                    <input
                      type="checkbox"
                      checked={preset.dwg.cleanup_pcp}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          dwg: { ...p.dwg, cleanup_pcp: e.target.checked },
                        }))
                      }
                    />
                    <span>{t(lang, "dwg.pcp")}</span>
                  </label>
                </div>
              </>
            )}

            {settingsTab === "ifc" && (
              <>
                <div className="adv-row">
                  <span className="field">
                    <span>{t(lang, "ifc.version")}</span>
                    <select
                      className="select-box"
                      value={preset.ifc.version}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          ifc: { ...p.ifc, version: e.target.value },
                        }))
                      }
                    >
                      <option value="IFC4RV">IFC4 Reference View</option>
                      <option value="IFC4DTV">IFC4 Design Transfer</option>
                      <option value="IFC2x3CV2">IFC2x3 Coord. View 2.0</option>
                    </select>
                  </span>

                  <span className="field">
                    <span>{t(lang, "ifc.detail")}</span>
                    <select
                      className="select-box"
                      value={preset.ifc.detail_level}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          ifc: {
                            ...p.ifc,
                            detail_level: e.target.value as ExportPreset["ifc"]["detail_level"],
                          },
                        }))
                      }
                    >
                      <option value="extra_low">{t(lang, "ifc.d_xlow")}</option>
                      <option value="low">{t(lang, "ifc.d_low")}</option>
                      <option value="medium">{t(lang, "ifc.d_med")}</option>
                      <option value="high">{t(lang, "ifc.d_high")}</option>
                    </select>
                  </span>

                  <span className="field">
                    <span>{t(lang, "ifc.coords")}</span>
                    <select
                      className="select-box"
                      value={preset.ifc.coordinates}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          ifc: {
                            ...p.ifc,
                            coordinates: e.target.value as ExportPreset["ifc"]["coordinates"],
                          },
                        }))
                      }
                    >
                      <option value="shared">{t(lang, "ifc.c_shared")}</option>
                      <option value="project_base">{t(lang, "ifc.c_pbp")}</option>
                      <option value="survey">{t(lang, "ifc.c_sp")}</option>
                      <option value="internal">{t(lang, "ifc.c_int")}</option>
                    </select>
                  </span>
                </div>

                <div className="adv-row">
                  <span className="field">
                    <span>{t(lang, "ifc.view")}</span>
                    <select
                      className="select-box"
                      value={preset.ifc.view}
                      onChange={(e) =>
                        updatePreset((p) => ({ ...p, ifc: { ...p.ifc, view: e.target.value } }))
                      }
                    >
                      <option value="">{t(lang, "ifc.view_default")}</option>
                      {(catalog?.views_3d || []).map((v) => (
                        <option key={v} value={v}>
                          {v}
                        </option>
                      ))}
                    </select>
                  </span>

                  <span className="field">
                    <span>{t(lang, "ifc.phase")}</span>
                    <select
                      className="select-box"
                      value={preset.ifc.phase}
                      onChange={(e) =>
                        updatePreset((p) => ({ ...p, ifc: { ...p.ifc, phase: e.target.value } }))
                      }
                    >
                      <option value="">{t(lang, "ifc.phase_default")}</option>
                      {(catalog?.phases || [])
                        .map((ph) => (typeof ph === "string" ? ph : ph.name))
                        .filter(Boolean)
                        .map((phName) => (
                          <option key={phName} value={phName}>
                            {phName}
                          </option>
                        ))}
                    </select>
                  </span>

                  <span className="field">
                    <span>{t(lang, "ifc.space_b")}</span>
                    <select
                      className="select-box"
                      value={preset.ifc.space_boundaries}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          ifc: { ...p.ifc, space_boundaries: Number(e.target.value) },
                        }))
                      }
                    >
                      <option value={0}>{t(lang, "ifc.sb0")}</option>
                      <option value={1}>{t(lang, "ifc.sb1")}</option>
                      <option value={2}>{t(lang, "ifc.sb2")}</option>
                    </select>
                  </span>
                </div>

                <div className="adv-row">
                  {(
                    [
                      ["user_psets_file", "ifc.user_psets"],
                      ["param_mapping_file", "ifc.param_map"],
                      ["class_mapping_file", "ifc.class_map"],
                    ] as const
                  ).map(([field, label]) => {
                    const val = preset.ifc[field];
                    return (
                      <span key={field} className="field">
                        <span>{t(lang, label)}</span>
                        <span className="file-pick" title={val || t(lang, "ifc.none_file")}>
                          <span className={val ? "" : "empty"}>
                            {val ? basename(val) : t(lang, "ifc.none_file")}
                          </span>
                          <button
                            type="button"
                            title={t(lang, "ifc.pick_file")}
                            onClick={() => void handlePickIfcFile(field, label)}
                          >
                            <FolderOpen size={12} strokeWidth={1.6} />
                          </button>
                          {val && (
                            <button
                              type="button"
                              title={t(lang, "ifc.clear_file")}
                              onClick={() =>
                                updatePreset((p) => ({
                                  ...p,
                                  ifc: { ...p.ifc, [field]: "" },
                                }))
                              }
                            >
                              <X size={11} strokeWidth={1.6} />
                            </button>
                          )}
                        </span>
                      </span>
                    );
                  })}
                </div>

                <div className="adv-row">
                  {(
                    [
                      ["visible_only", "ifc.visible"],
                      ["export_rooms_in_3d", "ifc.rooms3d"],
                      ["export_2d_elements", "ifc.grids2d"],
                      ["ifc_common_psets", "ifc.common"],
                      ["include_site_elevation", "ifc.site_elev"],
                      ["revit_psets", "ifc.revit_psets"],
                      ["base_quantities", "ifc.base_q"],
                    ] as const
                  ).map(([field, label]) => (
                    <label key={field} className="chk-inline">
                      <input
                        type="checkbox"
                        checked={preset.ifc[field]}
                        onChange={(e) =>
                          updatePreset((p) => ({
                            ...p,
                            ifc: { ...p.ifc, [field]: e.target.checked },
                          }))
                        }
                      />
                      <span>{t(lang, label)}</span>
                    </label>
                  ))}
                </div>
              </>
            )}

            {settingsTab === "images" && (
              <div className="adv-row">
                <span className="field">
                  <span>{t(lang, "img.format")}</span>
                  <div className="seg-group sm">
                    {(["png", "jpg", "tiff"] as const).map((f) => (
                      <button
                        key={f}
                        type="button"
                        className={`seg-btn ${preset.images.format === f ? "active" : ""}`}
                        onClick={() =>
                          updatePreset((p) => ({
                            ...p,
                            formats: p.formats.map((x) =>
                              x === "png" || x === "jpg" || x === "tiff" ? f : x
                            ),
                            images: { ...p.images, format: f },
                          }))
                        }
                      >
                        {f.toUpperCase()}
                      </button>
                    ))}
                  </div>
                </span>

                <span className="field">
                  <span>{t(lang, "img.width")}</span>
                  <select
                    className="select-box"
                    value={preset.images.width_px}
                    onChange={(e) =>
                      updatePreset((p) => ({
                        ...p,
                        images: { ...p.images, width_px: Number(e.target.value) },
                      }))
                    }
                  >
                    <option value={1920}>1920 px</option>
                    <option value={3840}>3840 px</option>
                    <option value={5120}>5120 px</option>
                  </select>
                </span>

                <span className="field">
                  <span>DPI</span>
                  <select
                    className="select-box"
                    value={preset.images.dpi}
                    onChange={(e) =>
                      updatePreset((p) => ({
                        ...p,
                        images: { ...p.images, dpi: Number(e.target.value) },
                      }))
                    }
                  >
                    <option value={150}>150 DPI</option>
                    <option value={300}>300 DPI</option>
                    <option value={600}>600 DPI</option>
                  </select>
                </span>
              </div>
            )}

            {settingsTab === "schedules" && (
              <>
                <div className="adv-row">
                  <span className="field">
                    <span>{t(lang, "sch.delim")}</span>
                    <div className="seg-group sm">
                      {(
                        [
                          [";", ";"],
                          [",", ","],
                          ["\\t", t(lang, "sch.tab")],
                        ] as const
                      ).map(([val, label]) => (
                        <button
                          key={val}
                          type="button"
                          className={`seg-btn ${preset.schedules.delimiter === val ? "active" : ""}`}
                          onClick={() =>
                            updatePreset((p) => ({
                              ...p,
                              schedules: { ...p.schedules, delimiter: val },
                            }))
                          }
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </span>

                  <span className="field">
                    <span>{t(lang, "sch.enc")}</span>
                    <select
                      className="select-box"
                      value={preset.schedules.encoding}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          schedules: {
                            ...p.schedules,
                            encoding: e.target.value as ExportPreset["schedules"]["encoding"],
                          },
                        }))
                      }
                    >
                      <option value="utf8-bom">UTF-8 (BOM · Excel)</option>
                      <option value="utf8">UTF-8</option>
                      <option value="cp1251">Windows-1251</option>
                    </select>
                  </span>
                </div>

                <div className="adv-row">
                  {(
                    [
                      ["include_title", "sch.title"],
                      ["include_headers", "sch.headers"],
                      ["include_totals", "sch.totals"],
                    ] as const
                  ).map(([field, label]) => (
                    <label key={field} className="chk-inline">
                      <input
                        type="checkbox"
                        checked={preset.schedules[field]}
                        onChange={(e) =>
                          updatePreset((p) => ({
                            ...p,
                            schedules: { ...p.schedules, [field]: e.target.checked },
                          }))
                        }
                      />
                      <span>{t(lang, label)}</span>
                    </label>
                  ))}
                </div>
              </>
            )}

            {settingsTab === "naming" && (
              <>
                <div className="adv-row">
                  <span className="field">
                    <span>{t(lang, "nam.template")}</span>
                  </span>
                  <input
                    ref={tplInputRef}
                    type="text"
                    className="tpl-input"
                    value={preset.naming.template}
                    onChange={(e) =>
                      updatePreset((p) => ({
                        ...p,
                        naming: { ...p.naming, template: e.target.value },
                      }))
                    }
                  />
                  <label className="chk-inline">
                    <input
                      type="checkbox"
                      checked={preset.naming.transliterate}
                      onChange={(e) =>
                        updatePreset((p) => ({
                          ...p,
                          naming: { ...p.naming, transliterate: e.target.checked },
                        }))
                      }
                    />
                    <span>{t(lang, "nam.translit")}</span>
                  </label>
                  <label className="chk-inline">
                    <input
                      type="checkbox"
                      checked={preset.naming.include_links}
                      onChange={(e) => {
                        const checked = e.target.checked;
                        updatePreset((p) => ({
                          ...p,
                          naming: { ...p.naming, include_links: checked },
                        }));
                        void refreshConnection(activeTarget, checked);
                      }}
                    />
                    <span>{t(lang, "nam.links")}</span>
                  </label>
                </div>

                <div className="tok-row">
                  {["{Date}", "{Section}", "{Number}", "{Name}", "{Rev}"].map((tok) => (
                    <button
                      key={tok}
                      type="button"
                      className="tok-btn"
                      onClick={() => insertToken(tok)}
                    >
                      {tok}
                    </button>
                  ))}
                </div>
              </>
            )}
          </div>
        </div>
      )}

      {/* 6. Expandable Failures & Notices Report */}
      {reportExpanded && hasReportDetails && (
        <div className="export-report">
          <div className="export-report-head">
            <span className="export-report-title">
              {noticeFailures.length > 0 && noticeItems.length > 0
                ? `${t(lang, "report.failures_title", { n: noticeFailures.length })}, ${t(
                    lang,
                    "report.notices_title",
                    { n: noticeItems.length }
                  ).toLowerCase()}`
                : noticeFailures.length > 0
                ? t(lang, "report.failures_title", { n: noticeFailures.length })
                : t(lang, "report.notices_title", { n: noticeItems.length })}
            </span>
            <button
              type="button"
              className="mini-action"
              onClick={() => setReportExpanded(false)}
            >
              {t(lang, "report.hide")}
            </button>
          </div>
          <div className="export-report-body">
            {noticeFailures.length > 0 && (
              <ul className="report-list">
                {noticeFailures.map((f, i) => (
                  <li key={`f-${i}`} className="report-item err">
                    {f.format && <span className="report-tag">{f.format.toUpperCase()}</span>}
                    <span className="report-msg">{f.message}</span>
                  </li>
                ))}
              </ul>
            )}
            {noticeItems.length > 0 && (
              <ul className="report-list">
                {noticeItems.map((msg, i) => (
                  <li key={`n-${i}`} className="report-item note">
                    <span className="report-msg">{msg}</span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      )}

      {/* 7. Progress + Calm Footer */}
      {exportActive && (
        <div className="progress-bar">
          <div className="progress-fill" />
        </div>
      )}

      <footer className="footer">
        <button
          type="button"
          className="dest-btn"
          disabled={exportBusy}
          title={outDir || t(lang, "dest.tip")}
          onClick={() => void handlePickOutDir()}
        >
          <Folder size={13.5} strokeWidth={1.6} />
          <span>{outDir ? shortPath(outDir) : "OUT"}</span>
        </button>

        <div className="footer-right">
          <span
            className={`summary-txt ${
              statusLine.kind === "err"
                ? "err"
                : statusLine.kind === "ok"
                ? "ok"
                : statusLine.kind === "neutral"
                ? "neutral"
                : ""
            } ${hasReportDetails && !exportActive ? "clickable" : ""}`}
            title={statusLine.text}
            onClick={() => {
              if (hasReportDetails && !exportActive) setReportExpanded((o) => !o);
            }}
          >
            {statusLine.text}
          </span>

          {hasReportDetails && !exportActive && (
            <button
              type="button"
              className="link-btn"
              onClick={() => setReportExpanded((o) => !o)}
            >
              {reportExpanded
                ? t(lang, "report.hide")
                : noticeFailures.length > 0
                ? t(lang, "report.details", { n: detailsCount })
                : t(lang, "report.notices", { n: detailsCount })}
            </button>
          )}

          {notice?.openPath && !exportActive && (
            <button
              type="button"
              className="link-btn"
              onClick={() => void openOutputFolder(notice.openPath!)}
            >
              {t(lang, "dest.open")}
            </button>
          )}

          <button
            ref={exportBtnRef}
            type="button"
            className={`btn-action ${exportActive ? "btn-cancel" : "btn-primary"}`}
            disabled={exportActive ? cancelBtnState.disabled : !canExport}
            title={
              exportActive && cancelBtnState.needsBridgeUpdate
                ? t(lang, "action.cancel_bridge_tip")
                : undefined
            }
            onClick={() => {
              if (exportActive) handleCancelClick();
              else void handleExport();
            }}
          >
            <span className="btn-action-face">
              {exportActive ? (
                cancelBtnState.label === "stopping" ? (
                  <>
                    <RefreshCw size={12.5} strokeWidth={1.7} className="spin" />
                    <span>{t(lang, "action.stopping")}</span>
                  </>
                ) : (
                  <>
                    <X size={13} strokeWidth={1.8} />
                    <span>{t(lang, "action.cancel")}</span>
                  </>
                )
              ) : (
                <>
                  <Download size={13} strokeWidth={1.8} />
                  <span>{t(lang, "action.export")}</span>
                </>
              )}
            </span>
            <span className="btn-action-sizer" aria-hidden="true">
              <Download size={13} strokeWidth={1.8} />
              <span>{t(lang, "action.export")}</span>
            </span>
            <span className="btn-action-sizer" aria-hidden="true">
              <X size={13} strokeWidth={1.8} />
              <span>{t(lang, "action.cancel")}</span>
            </span>
            <span className="btn-action-sizer" aria-hidden="true">
              <RefreshCw size={12.5} strokeWidth={1.7} />
              <span>{t(lang, "action.stopping")}</span>
            </span>
          </button>
        </div>
      </footer>

      {conflictPrompt && (
        <div
          className="modal-backdrop"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) resolveConflictPrompt("cancel");
          }}
        >
          <div
            ref={modalRef}
            className="modal-dialog"
            role="dialog"
            aria-modal="true"
            aria-labelledby="conflict-dialog-title"
            aria-describedby="conflict-dialog-desc"
          >
            <h2 id="conflict-dialog-title" className="modal-title">
              {t(lang, "conflict.title")}
            </h2>
            <p id="conflict-dialog-desc" className="modal-desc">
              {conflictPrompt.planned_count >= conflictPrompt.existing.length &&
              conflictPrompt.planned_count > 0
                ? t(lang, "conflict.desc", {
                    existing: conflictPrompt.existing.length,
                    planned: conflictPrompt.planned_count,
                  })
                : t(lang, "conflict.desc_count", {
                    existing: conflictPrompt.existing.length,
                  })}
            </p>
            <ul className="modal-file-list">
              {conflictPrompt.existing.map((fullPath, idx) => (
                <li key={`${fullPath}-${idx}`} className="modal-file-item" title={fullPath}>
                  {basename(fullPath)}
                </li>
              ))}
            </ul>
            {!conflictPrompt.can_rename && (
              <p className="modal-note">{t(lang, "conflict.bridge_note")}</p>
            )}
            <div className="modal-actions">
              <button
                type="button"
                className="btn-secondary btn-replace"
                onClick={() => resolveConflictPrompt("replace")}
              >
                {t(lang, "conflict.replace")}
              </button>
              <button
                ref={modalCancelBtnRef}
                type="button"
                className="btn-secondary"
                onClick={() => resolveConflictPrompt("cancel")}
              >
                {t(lang, "conflict.cancel")}
              </button>
              <button
                ref={modalRenameBtnRef}
                type="button"
                className="btn-primary"
                disabled={!conflictPrompt.can_rename}
                title={!conflictPrompt.can_rename ? t(lang, "conflict.bridge_note") : undefined}
                onClick={() => resolveConflictPrompt("rename")}
              >
                {t(lang, "conflict.rename")}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
