import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  naturalCompare,
  renderItemStem,
  resolveFileNames,
  resolveScheduleNames,
  sanitizeFileName,
  sanitizeScheduleName,
} from "./filenames.ts";

const fixturesUrl = new URL("../tests/fixtures/filenames.json", import.meta.url);
const fixtures = JSON.parse(readFileSync(fixturesUrl, "utf8"));

test("shared fixtures in tests/fixtures/filenames.json", async (t) => {
  for (const fx of fixtures) {
    await t.test(fx.name, () => {
      const res = resolveFileNames(fx.items, fx.template, fx.transliterate);
      assert.deepEqual(res.names, fx.expected);
    });
  }
});

test("tokens are case-insensitive, trimmed, and support PlotExporter globals", () => {
  const now = new Date(2026, 4, 9); // 2026-05-09 local
  const ctx = {
    now,
    format: "PDF",
    document: "Model_AR",
    projectNumber: "PRJ-01",
    projectName: "Tower",
  };

  const sheet = {
    id: 1,
    kind: "sheet",
    number: "A-101",
    name: "Floor Plan",
    section: "AR",
    rev: "03",
    paper: "A1",
  };

  assert.equal(
    renderItemStem(sheet, "{ date }_{ yyyy }_{ mm }_{ dd }_{ Format }_{ doc }", false, ctx),
    "2026-05-09_2026_05_09_PDF_Model_AR"
  );
  assert.equal(
    renderItemStem(sheet, "{ Project Number }_{ project_name }_{ SHEET NUMBER }_{ Sheet_Name }_{ Paper }", false, ctx),
    "PRJ-01_Tower_A-101_Floor_Plan_A1"
  );
  assert.equal(
    renderItemStem(sheet, "{  revision  }_{ Section }", false, ctx),
    "03_AR"
  );
});

test("unknown tokens stay visible as entered", () => {
  const sheet = { id: 1, kind: "sheet", number: "A-101", name: "Plan" };
  assert.equal(
    renderItemStem(sheet, "{Number}_{CustomParam}", false, { document: "Model" }),
    "A-101_{CustomParam}"
  );
  // Global tokens whose context is unavailable also stay visible
  assert.equal(
    renderItemStem(sheet, "{Number}_{Project}", false),
    "A-101_{Project}"
  );
});

test("views use view name for {Number} and empty strings for sheet-only tokens", () => {
  const view = { id: 42, kind: "view", name: "Level 1" };
  assert.equal(
    renderItemStem(view, "{Section}_{Number}_{Rev}", false),
    "Level_1"
  );
});

test("linked items sort after host document, then by link name, then by id", () => {
  const items = [
    { id: 1, kind: "sheet", number: "A-1", name: "Plan", link: "Link_B" },
    { id: 5, kind: "sheet", number: "A-1", name: "Plan", link: "link_a" },
    { id: 9, kind: "sheet", number: "A-1", name: "Plan" }, // host
    { id: 2, kind: "sheet", number: "A-1", name: "Plan", link: "Link_A" },
  ];

  const res = resolveFileNames(items, "{Number}_{Name}", false);
  // Sort order:
  // 1) host id 9 -> A-1_Plan
  // 2) Link_A id 2 -> A-1_Plan_2
  // 3) link_a id 5 -> A-1_Plan_3
  // 4) Link_B id 1 -> A-1_Plan_4
  assert.deepEqual(res.names, [
    "A-1_Plan_4",
    "A-1_Plan_3",
    "A-1_Plan",
    "A-1_Plan_2",
  ]);
  assert.equal(res.renamedCount, 3);
  assert.equal(res.renamedIndices.has(2), false);
  assert.equal(res.renamedIndices.has(0), true);
  assert.equal(res.renamedIndices.has(1), true);
  assert.equal(res.renamedIndices.has(3), true);
});

test("sanitizeFileName trims, collapses underscores, handles control chars and empty fallback", () => {
  assert.equal(sanitizeFileName("  ..__A / B:C*D?__..  "), "A_B_C_D");
  assert.equal(sanitizeFileName("a\x00b\x1fc"), "a_b_c");
  assert.equal(sanitizeFileName("...___   "), "export");
});

test("sanitizeScheduleName matches schedules.rs rules and ignores transliteration", () => {
  // Does NOT collapse adjacent underscores, preserves Cyrillic, empty -> "schedule"
  assert.equal(sanitizeScheduleName("Экспликация / помещений"), "Экспликация___помещений");
  assert.equal(sanitizeScheduleName("  ..__  "), "schedule");
  assert.equal(sanitizeScheduleName("Ведомость дверей"), "Ведомость_дверей");
});

test("resolveScheduleNames sorts by ascending id and suffixes collisions case-insensitively", () => {
  const items = [
    { id: 30, name: "Rooms" },
    { id: 10, name: "ROOMS" },
    { id: 20, name: "Rooms_2" },
    { id: 40, name: "Doors" },
  ];

  // Sorted by id:
  // id 10 "ROOMS" -> ROOMS
  // id 20 "Rooms_2" -> Rooms_2
  // id 30 "Rooms" -> collision with ROOMS, Rooms_2 taken -> Rooms_3
  // id 40 "Doors" -> Doors
  const res = resolveScheduleNames(items);
  assert.deepEqual(res.names, ["Rooms_3", "ROOMS", "Rooms_2", "Doors"]);
  assert.equal(res.renamedCount, 1);
  assert.deepEqual([...res.renamedIndices], [0]);
});

test("naturalCompare orders numeric segments numerically and text case-insensitively", () => {
  assert.ok(naturalCompare("A-2", "A-10") < 0);
  assert.ok(naturalCompare("A-10", "A-2") > 0);
  assert.equal(naturalCompare("a-01", "A-1"), 0);
});

test("linked models are ordered by the numbers in their names, as in the bridge", () => {
  const items = [
    { id: 1, kind: "sheet", number: "1", name: "Plan", link: "Block 10" },
    { id: 2, kind: "sheet", number: "1", name: "Plan", link: "Block 2" },
  ];
  assert.deepEqual(resolveFileNames(items, "{Name}", false).names, ["Plan_2", "Plan"]);
});
