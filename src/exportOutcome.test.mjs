import test from "node:test";
import assert from "node:assert/strict";
import {
  CANCEL_GUARD_MS,
  chooseOnConflict,
  classifyExportOutcome,
  classifyUpdateError,
  documentKey,
  getCancelButtonState,
  isDocumentChangedError,
  resolveSelectionAfterRefresh,
} from "./exportOutcome.ts";

test("classifyExportOutcome: full success without notices", () => {
  const res = classifyExportOutcome({
    exported_count: 5,
    planned_count: 5,
    failed_count: 0,
    failures: [],
    notices: [],
    out_dir: "D:\\OUT",
    zip_path: "D:\\OUT\\OUT.zip",
  });

  assert.equal(res.status, "success");
  assert.equal(res.isError, false);
  assert.equal(res.exportedCount, 5);
  assert.equal(res.failedCount, 0);
  assert.equal(res.firstFailureMessage, null);
  assert.equal(res.hasDetails, false);
  assert.equal(res.openPath, "D:\\OUT");
  assert.equal(res.zipPath, "D:\\OUT\\OUT.zip");
});

test("classifyExportOutcome: success with notices stays non-error and exposes notices", () => {
  const res = classifyExportOutcome({
    exported_count: 4,
    failed_count: 0,
    notices: ["Renamed duplicate file Plan.pdf to Plan_2.pdf"],
    out_dir: "D:\\OUT",
  });

  assert.equal(res.status, "success");
  assert.equal(res.isError, false);
  assert.equal(res.hasDetails, true);
  assert.deepEqual(res.notices, ["Renamed duplicate file Plan.pdf to Plan_2.pdf"]);
  assert.equal(res.openPath, "D:\\OUT");
});

test("classifyExportOutcome: partial failure when some exported and some failed", () => {
  const res = classifyExportOutcome({
    exported_count: 3,
    planned_count: 5,
    failed_count: 2,
    failures: [
      { format: "dwg", message: "DWG setup not found" },
      { format: "pdf", message: "Sheet A-104 failed to print" },
    ],
    notices: ["Renamed 1 file"],
    out_dir: "D:\\OUT",
  });

  assert.equal(res.status, "partial");
  assert.equal(res.isError, true);
  assert.equal(res.exportedCount, 3);
  assert.equal(res.failedCount, 2);
  assert.equal(res.firstFailureMessage, "DWG setup not found");
  assert.equal(res.hasDetails, true);
  assert.equal(res.openPath, "D:\\OUT");
});

test("classifyExportOutcome: partial failure inferred from non-empty failures list even if failed_count omitted", () => {
  const res = classifyExportOutcome({
    exported_count: 2,
    failures: [{ format: "ifc", message: "IFC export returned false" }],
    out_dir: "D:\\OUT",
  });

  assert.equal(res.status, "partial");
  assert.equal(res.isError, true);
  assert.equal(res.failedCount, 1);
  assert.equal(res.firstFailureMessage, "IFC export returned false");
});

test("classifyExportOutcome: complete failure when 0 exported with failures", () => {
  const res = classifyExportOutcome({
    exported_count: 0,
    failed_count: 2,
    failures: [{ format: "pdf", message: "Output directory is read-only" }],
    out_dir: "D:\\OUT",
  });

  assert.equal(res.status, "failure");
  assert.equal(res.isError, true);
  assert.equal(res.exportedCount, 0);
  assert.equal(res.failedCount, 2);
  assert.equal(res.firstFailureMessage, "Output directory is read-only");
  assert.equal(res.openPath, "D:\\OUT");
});

test("classifyExportOutcome: complete failure when 0 exported and 0 failures reported", () => {
  const res = classifyExportOutcome({
    exported_count: 0,
    out_dir: "D:\\OUT",
  });

  assert.equal(res.status, "failure");
  assert.equal(res.isError, true);
  assert.equal(res.exportedCount, 0);
  assert.equal(res.failedCount, 0);
  assert.equal(res.firstFailureMessage, null);
  assert.equal(res.hasDetails, false);
  assert.equal(res.openPath, "D:\\OUT");
});

test("isDocumentChangedError matches document mismatch messages without false positives", () => {
  assert.equal(isDocumentChangedError("Active document changed from A.rvt to B.rvt"), true);
  assert.equal(isDocumentChangedError("document_changed: expected ModelA, got ModelB"), true);
  assert.equal(isDocumentChangedError("Document mismatch: expected 'A.rvt'"), true);
  assert.equal(isDocumentChangedError("Expected document 'A.rvt', but active document is 'B.rvt'"), true);
  assert.equal(isDocumentChangedError("Активный документ изменился"), true);

  assert.equal(isDocumentChangedError("No active Revit document is open."), false);
  assert.equal(isDocumentChangedError("Revit PDF export did not produce a PDF."), false);
  assert.equal(isDocumentChangedError(""), false);
});

test("resolveSelectionAfterRefresh leaves fresh load and switched doc unselected, and preserves valid ids on same-doc refresh", () => {
  const docA = documentKey({ document: "ProjA.rvt", path: "D:\\A\\ProjA.rvt" });
  const docB = documentKey({ document: "ProjB.rvt", path: "D:\\B\\ProjB.rvt" });

  // Fresh load starts empty (sheets and views are not pre-selected by default)
  const fresh = resolveSelectionAfterRefresh({
    prevDocKey: null,
    nextDocKey: docA,
    prevSelected: new Set(),
    allCatalogIds: [101, 102, 103],
  });
  assert.deepEqual([...fresh], []);

  // Same document refresh preserves user's partial selection and drops removed IDs
  const same = resolveSelectionAfterRefresh({
    prevDocKey: docA,
    nextDocKey: docA,
    prevSelected: new Set([102, 999]),
    allCatalogIds: [101, 102, 103, 104],
  });
  assert.deepEqual([...same], [102]);

  // Different document clears old IDs and starts empty
  const switched = resolveSelectionAfterRefresh({
    prevDocKey: docA,
    nextDocKey: docB,
    prevSelected: new Set([102]),
    allCatalogIds: [201, 202],
  });
  assert.deepEqual([...switched], []);

  // Explicit clear (after active-document-changed export failure) leaves selection empty
  const cleared = resolveSelectionAfterRefresh({
    prevDocKey: docA,
    nextDocKey: docB,
    prevSelected: new Set([101, 102]),
    allCatalogIds: [201, 202],
    clearSelection: true,
  });
  assert.deepEqual([...cleared], []);
});

test("classifyExportOutcome: cancelled in queue (0 files) is neutral with no open-folder link", () => {
  const res = classifyExportOutcome({
    exported_count: 0,
    planned_count: 5,
    failed_count: 0,
    failures: [],
    notices: [],
    out_dir: "D:\\OUT",
    cancelled: true,
  });

  assert.equal(res.status, "cancelled");
  assert.equal(res.isError, false);
  assert.equal(res.exportedCount, 0);
  assert.equal(res.failedCount, 0);
  assert.equal(res.hasDetails, false);
  assert.equal(res.openPath, undefined);
});

test("classifyExportOutcome: cancelled after writing files exposes openPath and real failures", () => {
  const res = classifyExportOutcome({
    exported_count: 3,
    planned_count: 8,
    failed_count: 1,
    failures: [{ format: "dwg", message: "Sheet A-102 failed" }],
    notices: [],
    out_dir: "D:\\OUT",
    cancelled: true,
  });

  assert.equal(res.status, "cancelled");
  assert.equal(res.isError, false);
  assert.equal(res.exportedCount, 3);
  assert.equal(res.failedCount, 1);
  assert.equal(res.hasDetails, true);
  assert.equal(res.firstFailureMessage, "Sheet A-102 failed");
  assert.equal(res.openPath, "D:\\OUT");
});

test("classifyExportOutcome: cancelled=false keeps normal success classification", () => {
  const res = classifyExportOutcome({
    exported_count: 5,
    planned_count: 5,
    failed_count: 0,
    failures: [],
    out_dir: "D:\\OUT",
    cancelled: false,
  });

  assert.equal(res.status, "success");
  assert.equal(res.isError, false);
  assert.equal(res.openPath, "D:\\OUT");
});

test("getCancelButtonState: respects capability, scope, 600ms guard, and stopping", () => {
  // Sheets with cancel_export capability during first 600ms guard
  const guarded = getCancelButtonState({
    scope: "sheets",
    capabilities: ["on_conflict", "cancel_export"],
    stopping: false,
    elapsedMs: CANCEL_GUARD_MS - 1,
  });
  assert.equal(guarded.supported, true);
  assert.equal(guarded.inGuardWindow, true);
  assert.equal(guarded.disabled, false);
  assert.equal(guarded.canClick, false);
  assert.equal(guarded.label, "cancel");
  assert.equal(guarded.needsBridgeUpdate, false);

  // At 600ms threshold, clicks are accepted
  const ready = getCancelButtonState({
    scope: "views",
    capabilities: ["cancel_export"],
    stopping: false,
    elapsedMs: CANCEL_GUARD_MS,
  });
  assert.equal(ready.supported, true);
  assert.equal(ready.inGuardWindow, false);
  assert.equal(ready.disabled, false);
  assert.equal(ready.canClick, true);
  assert.equal(ready.label, "cancel");

  // Stopping disables button and switches label
  const stopping = getCancelButtonState({
    scope: "sheets",
    capabilities: ["cancel_export"],
    stopping: true,
    elapsedMs: 1200,
  });
  assert.equal(stopping.disabled, true);
  assert.equal(stopping.canClick, false);
  assert.equal(stopping.label, "stopping");

  // Old bridge without cancel_export disables cancel for sheets and views
  const unsupportedSheets = getCancelButtonState({
    scope: "sheets",
    capabilities: [],
    stopping: false,
    elapsedMs: 2000,
  });
  assert.equal(unsupportedSheets.supported, false);
  assert.equal(unsupportedSheets.disabled, true);
  assert.equal(unsupportedSheets.canClick, false);
  assert.equal(unsupportedSheets.needsBridgeUpdate, true);

  const unsupportedViews = getCancelButtonState({
    scope: "views",
    capabilities: undefined,
    stopping: false,
    elapsedMs: 2000,
  });
  assert.equal(unsupportedViews.supported, false);
  assert.equal(unsupportedViews.disabled, true);
  assert.equal(unsupportedViews.needsBridgeUpdate, true);

  // Schedules always support cancel even with old/empty bridge capabilities
  const schedulesGuarded = getCancelButtonState({
    scope: "schedules",
    capabilities: [],
    stopping: false,
    elapsedMs: 100,
  });
  assert.equal(schedulesGuarded.supported, true);
  assert.equal(schedulesGuarded.disabled, false);
  assert.equal(schedulesGuarded.canClick, false);
  assert.equal(schedulesGuarded.needsBridgeUpdate, false);

  const schedulesReady = getCancelButtonState({
    scope: "schedules",
    capabilities: undefined,
    stopping: false,
    elapsedMs: 700,
  });
  assert.equal(schedulesReady.supported, true);
  assert.equal(schedulesReady.disabled, false);
  assert.equal(schedulesReady.canClick, true);
});

test("chooseOnConflict: picks rename when no conflicts and supported, replace otherwise, prompts on conflicts", () => {
  // No conflicts: use rename when canRename is true to protect files appearing between check and export
  assert.equal(chooseOnConflict({ hasConflicts: false, canRename: true }), "rename");
  // No conflicts on old bridge without rename support: fall back to replace
  assert.equal(chooseOnConflict({ hasConflicts: false, canRename: false }), "replace");

  // Conflicts without user choice -> prompt modal
  assert.equal(chooseOnConflict({ hasConflicts: true, canRename: true }), "prompt");
  assert.equal(chooseOnConflict({ hasConflicts: true, canRename: false }), "prompt");

  // Conflicts with explicit user choice
  assert.equal(
    chooseOnConflict({ hasConflicts: true, canRename: true, userChoice: "replace" }),
    "replace"
  );
  assert.equal(
    chooseOnConflict({ hasConflicts: true, canRename: true, userChoice: "rename" }),
    "rename"
  );
  assert.equal(
    chooseOnConflict({ hasConflicts: true, canRename: false, userChoice: "replace" }),
    "replace"
  );
  // Disallow rename when bridge does not support it
  assert.equal(
    chooseOnConflict({ hasConflicts: true, canRename: false, userChoice: "rename" }),
    "cancel"
  );
  assert.equal(
    chooseOnConflict({ hasConflicts: true, canRename: true, userChoice: "cancel" }),
    "cancel"
  );
});

test("classifyUpdateError categorizes HTTP, curl, rate limit, checksum and 404 errors", () => {
  assert.equal(
    classifyUpdateError("HTTP request failed: curl: (22) The requested URL returned error: 504"),
    "unavailable"
  );
  assert.equal(
    classifyUpdateError("HTTP request failed: curl: (22) The requested URL returned error: 404"),
    "no_release"
  );
  assert.equal(classifyUpdateError("No published releases found (404)"), "no_release");
  assert.equal(
    classifyUpdateError("HTTP request failed: curl: (22) The requested URL returned error: 403"),
    "rate_limit"
  );
  assert.equal(
    classifyUpdateError("HTTP request failed: curl: (28) Operation timed out after 15000 ms"),
    "network"
  );
  assert.equal(
    classifyUpdateError("CHECKSUM_MISMATCH: expected abc, got def"),
    "checksum"
  );
  assert.equal(classifyUpdateError("Unexpected failure"), "unknown");
});
