import type { ExportFailure } from "./types";

export interface ExportOutcomeInput {
  exported_count: number;
  planned_count?: number;
  failed_count?: number;
  failures?: ExportFailure[];
  notices?: string[];
  out_dir?: string;
}

export type ExportOutcomeStatus = "success" | "partial" | "failure";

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
}

/**
 * Classifies an export result as "success", "partial" (some exported, some failed),
 * or "failure" (0 files exported).
 */
export function classifyExportOutcome(res: ExportOutcomeInput): ExportOutcome {
  const failures = Array.isArray(res.failures) ? res.failures : [];
  const notices = Array.isArray(res.notices)
    ? res.notices.filter((n) => typeof n === "string" && n.trim().length > 0)
    : [];
  const exportedCount = Math.max(0, res.exported_count ?? 0);
  const failedCount = Math.max(0, res.failed_count ?? 0, failures.length);

  let status: ExportOutcomeStatus;
  if (exportedCount === 0) {
    status = "failure";
  } else if (failedCount > 0) {
    status = "partial";
  } else {
    status = "success";
  }

  const firstFailureMessage =
    failures.find((f) => typeof f.message === "string" && f.message.trim().length > 0)?.message.trim() ??
    null;

  return {
    status,
    exportedCount,
    failedCount,
    failures,
    notices,
    firstFailureMessage,
    hasDetails: failures.length > 0 || notices.length > 0,
    isError: status !== "success",
    openPath: res.out_dir || undefined,
  };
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
    return new Set(params.allCatalogIds);
  }
  return params.prevSelected;
}
