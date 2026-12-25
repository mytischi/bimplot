import test from "node:test";
import assert from "node:assert/strict";
import {
  classifyExportOutcome,
  documentKey,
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
  });

  assert.equal(res.status, "success");
  assert.equal(res.isError, false);
  assert.equal(res.exportedCount, 5);
  assert.equal(res.failedCount, 0);
  assert.equal(res.firstFailureMessage, null);
  assert.equal(res.hasDetails, false);
  assert.equal(res.openPath, "D:\\OUT");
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

test("resolveSelectionAfterRefresh handles fresh load, same doc, different doc, and explicit clear", () => {
  const docA = documentKey({ document: "ProjA.rvt", path: "D:\\A\\ProjA.rvt" });
  const docB = documentKey({ document: "ProjB.rvt", path: "D:\\B\\ProjB.rvt" });

  // Fresh load selects all
  const fresh = resolveSelectionAfterRefresh({
    prevDocKey: null,
    nextDocKey: docA,
    prevSelected: new Set(),
    allCatalogIds: [101, 102, 103],
  });
  assert.deepEqual([...fresh], [101, 102, 103]);

  // Same document refresh preserves user's partial selection
  const same = resolveSelectionAfterRefresh({
    prevDocKey: docA,
    nextDocKey: docA,
    prevSelected: new Set([102]),
    allCatalogIds: [101, 102, 103, 104],
  });
  assert.deepEqual([...same], [102]);

  // Different document clears old IDs and selects all new IDs
  const switched = resolveSelectionAfterRefresh({
    prevDocKey: docA,
    nextDocKey: docB,
    prevSelected: new Set([102]),
    allCatalogIds: [201, 202],
  });
  assert.deepEqual([...switched], [201, 202]);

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
