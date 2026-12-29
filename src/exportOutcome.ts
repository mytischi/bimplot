import type { ConflictPolicy, ExportFailure, ScopeKind } from "./types";

export const CANCEL_GUARD_MS = 600;

export interface ExportOutcomeInput {
  exported_count: number;
  planned_count?: number;
  failed_count?: number;
  failures?: ExportFailure[];
  notices?: string[];
  out_dir?: string;
  zip_path?: string | null;
  cancelled?: boolean;
}

export type ExportOutcomeStatus = "success" | "partial" | "failure" | "cancelled";

export interface ExportOutcome {
  status: ExportOutcomeStatus;
  exportedCount: number;
  failedCount: number;
  failures: ExportFailure[];
  notices: string[];
  firstFailureMessage: string | null;
  hasDetails: boolean;
  isError: boolean;
  openPath?: string;
  zipPath?: string;
}

/**
 * Classifies an export result as "cancelled", "success", "partial"
 * (some exported, some failed), or "failure" (0 files exported).
 */
export function classifyExportOutcome(res: ExportOutcomeInput): ExportOutcome {
  const failures = Array.isArray(res.failures) ? res.failures : [];
  const notices = Array.isArray(res.notices)
    ? res.notices.filter((n) => typeof n === "string" && n.trim().length > 0)
    : [];
  const exportedCount = Math.max(0, res.exported_count ?? 0);
  const failedCount = Math.max(0, res.failed_count ?? 0, failures.length);
  const firstFailureMessage =
    failures.find((f) => typeof f.message === "string" && f.message.trim().length > 0)?.message.trim() ??
    null;
  const hasDetails = failures.length > 0 || notices.length > 0;
  const zipPath =
    typeof res.zip_path === "string" && res.zip_path.trim().length > 0
      ? res.zip_path.trim()
      : undefined;

  if (res.cancelled === true) {
    return {
      status: "cancelled",
      exportedCount,
      failedCount,
      failures,
      notices,
      firstFailureMessage,
      hasDetails,
      isError: false,
      openPath: exportedCount > 0 && res.out_dir ? res.out_dir : undefined,
      zipPath,
    };
  }

  let status: ExportOutcomeStatus;
  if (exportedCount === 0) {
    status = "failure";
  } else if (failedCount > 0) {
    status = "partial";
  } else {
    status = "success";
  }

  return {
    status,
    exportedCount,
    failedCount,
    failures,
    notices,
    firstFailureMessage,
    hasDetails,
    isError: status !== "success",
    openPath: res.out_dir || undefined,
    zipPath,
  };
}

export interface CancelButtonStateInput {
  scope: ScopeKind;
  capabilities?: readonly string[] | null;
  stopping: boolean;
  elapsedMs: number;
  guardMs?: number;
}

export interface CancelButtonState {
  supported: boolean;
  inGuardWindow: boolean;
  canClick: boolean;
  disabled: boolean;
  label: "cancel" | "stopping";
  needsBridgeUpdate: boolean;
}

export function getCancelButtonState(input: CancelButtonStateInput): CancelButtonState {
  const guardMs = input.guardMs ?? CANCEL_GUARD_MS;
  const supported =
    input.scope === "schedules" ||
    (Array.isArray(input.capabilities) && input.capabilities.includes("cancel_export"));
  const inGuardWindow = input.elapsedMs < guardMs;
  const disabled = !supported || input.stopping;
  const canClick = supported && !input.stopping && !inGuardWindow;

  return {
    supported,
    inGuardWindow,
    canClick,
    disabled,
    label: input.stopping ? "stopping" : "cancel",
    needsBridgeUpdate: !supported,
  };
}

export interface ChooseOnConflictInput {
  hasConflicts: boolean;
  canRename: boolean;
  userChoice?: ConflictPolicy | "cancel" | null;
}

export function chooseOnConflict(
  input: ChooseOnConflictInput
): ConflictPolicy | "cancel" | "prompt" {
  if (!input.hasConflicts) {
    return input.canRename ? "rename" : "replace";
  }
  if (input.userChoice === "cancel") {
    return "cancel";
  }
  if (input.userChoice === "replace") {
    return "replace";
  }
  if (input.userChoice === "rename") {
    return input.canRename ? "rename" : "cancel";
  }
  return "prompt";
}

const DOC_CHANGED_PATTERNS: readonly RegExp[] = [
  /document[_\s-]?changed/i,
  /document[_\s-]?mismatch/i,
  /wrong[_\s-]?document/i,
  /expected\s+(?:revit\s+)?document/i,
  /active\s+(?:revit\s+)?document\s+(?:has\s+)?changed/i,
  /different\s+(?:revit\s+)?document/i,
  /switched\s+(?:to\s+(?:a\s+|another\s+)?)?document/i,
  /no\s+longer\s+(?:the\s+)?active\s+document/i,
  /активн\w*\s+документ\s+изменил/i,
  /документ\s+изменил/i,
  /открыт\s+другой\s+документ/i,
];

export function isDocumentChangedError(message: string): boolean {
  if (!message) return false;
  return DOC_CHANGED_PATTERNS.some((rx) => rx.test(message));
}

export function documentKey(
  doc: { document?: string; path?: string } | null | undefined
): string | null {
  if (!doc) return null;
  const title = (doc.document ?? "").trim().toLowerCase();
  const path = (doc.path ?? "").trim().toLowerCase();
  if (!title && !path) return null;
  return `${path}\0${title}`;
}

export function resolveSelectionAfterRefresh(params: {
  prevDocKey: string | null;
  nextDocKey: string | null;
  prevSelected: Set<number>;
  allCatalogIds: readonly number[];
  clearSelection?: boolean;
}): Set<number> {
  if (params.clearSelection) {
    return new Set();
  }
  const isFreshLoad = params.prevDocKey === null;
  const docChanged =
    params.prevDocKey !== null &&
    params.nextDocKey !== null &&
    params.prevDocKey !== params.nextDocKey;

  if (isFreshLoad || docChanged) {
    return new Set();
  }
  const validIds = new Set(params.allCatalogIds);
  const preserved = new Set<number>();
  for (const id of params.prevSelected) {
    if (validIds.has(id)) preserved.add(id);
  }
  return preserved;
}

export type UpdateErrorKind =
  | "no_release"
  | "unavailable"
  | "rate_limit"
  | "network"
  | "checksum"
  | "unknown";

export function classifyUpdateError(message: string): UpdateErrorKind {
  const m = (message || "").toLowerCase();
  if (!m.trim()) return "unknown";
  if (m.includes("404") || m.includes("not found") || m.includes("no published releases")) {
    return "no_release";
  }
  if (m.includes("checksum") || m.includes("sha-256") || m.includes("sha256")) {
    return "checksum";
  }
  if (m.includes("403") || m.includes("429") || m.includes("rate limit")) {
    return "rate_limit";
  }
  if (
    /\b50[0234]\b/.test(m) ||
    m.includes("gateway") ||
    m.includes("service unavailable") ||
    m.includes("bad gateway")
  ) {
    return "unavailable";
  }
  if (
    /curl:\s*\((?:5|6|7|28|35|52|56)\)/.test(m) ||
    m.includes("timed out") ||
    m.includes("timeout") ||
    m.includes("could not resolve") ||
    m.includes("failed to connect") ||
    m.includes("unable to connect") ||
    m.includes("network")
  ) {
    return "network";
  }
  return "unknown";
}
