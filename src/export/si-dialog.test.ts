/**
 * The "For SI…" dialog's pure logic (ADR-021 B12 amendment, Part B). Each gate has a negative
 * control named on its test: the mutation of `si-dialog.ts` that turns the named assertion red.
 */
import { describe, expect, it } from "vitest";

import type { SiPlan, SiPrefixCheck, SiSeedReport, SiUnitPlan } from "../types";
import {
  type CheckState,
  type SiForm,
  editableUnits,
  exportArgs,
  exportGate,
  importGate,
  initialPrefixes,
  needsReservedConfirmation,
  newNumberingText,
  newPrefixesNeeded,
  seedReportLines,
  sharedPrefixWarnings,
  upperCasePrefix,
} from "./si-dialog";

function unit(unit_id: string, name: string, uncoded: number, held: [string, number][] = [], proposal: string | null = null): SiUnitPlan {
  const coded = held.reduce((n, [, c]) => n + c, 0);
  return {
    unit_id,
    name,
    codable: coded + uncoded,
    coded,
    uncoded,
    held: held.map(([prefix, count]) => ({ prefix, count })),
    proposal: proposal ? { prefix: proposal, allowed: true, blocked_by_job: null, new: held.length === 0 } : null,
    reason: proposal ? { kind: "from_group_name" } : { kind: "no_digits_in_name" },
  };
}

function plan(units: SiUnitPlan[], staleCount = 0): SiPlan {
  return {
    group_id: "root",
    group_name: "Sultones",
    units,
    stale: Array.from({ length: staleCount }, (_, i) => ({ job_id: `s${i}`, title: `stale ${i}`, code: null, reason: "old_parser_version" as const })),
  };
}

function check(unit_id: string, typed: string, allowed: boolean, isNew: boolean, refusal: string | null = null): CheckState {
  const c: SiPrefixCheck = { unit_id, typed, prefix: typed, allowed, new: isNew, refusal, holder: null };
  return { state: "done", check: c };
}

function form(text: Record<string, string>, checks: Record<string, CheckState>, ticked: string[] = [], allowStale = false): SiForm {
  return { text, checks, ticked: new Set(ticked), allowStale };
}

const idle = { busy: false, reparsing: false };

describe("prefix fields", () => {
  it("upper-cases ASCII only, as the backend does", () => {
    expect(upperCasePrefix("e1a")).toBe("E1A");
    expect(upperCasePrefix("ß")).toBe("ß"); // never "SS" — the backend's to_ascii_uppercase keeps it, then refuses it
    expect(upperCasePrefix("é4")).toBe("é4");
  });

  // NEGATIVE CONTROL: make `editableUnits` return every unit → red at [ctl:coded_no_field].
  it("offers a field only to a unit with an uncoded job, pre-filled with the proposal", () => {
    const p = plan([unit("root", "Sultones", 0), unit("g1", "E1 minima", 0, [["E1", 311]], "E1"), unit("g5", "Stage 5", 3, [], "E5")]);
    expect(editableUnits(p).map((u) => u.unit_id), "[ctl:coded_no_field]").toEqual(["g5"]);
    expect(initialPrefixes(p), "[ctl:coded_no_field]").toEqual({ g5: "E5" });
    expect(initialPrefixes(plan([unit("g", "No number", 2)]))).toEqual({ g: "" });
  });
});

describe("the Export gate", () => {
  const one = plan([unit("g5", "Stage 5", 3, [], "E5")]);

  // NEGATIVE CONTROL: drop the "tick the new numbering" loop from `exportGate` → red at [ctl:tick_gates_export].
  it("needs the new-numbering tick for a new prefix, and sends only that tick", () => {
    const unticked = form({ g5: "E5" }, { g5: check("g5", "E5", true, true) });
    expect(newPrefixesNeeded(one, unticked)).toEqual(["E5"]);
    const gate = exportGate(one, unticked, idle);
    expect(gate.enabled, "[ctl:tick_gates_export]").toBe(false);
    expect(gate.reasons).toContain("E5: tick the new numbering");

    const ticked = form({ g5: "E5" }, { g5: check("g5", "E5", true, true) }, ["E5", "E9"]);
    expect(exportGate(one, ticked, idle)).toEqual({ enabled: true, reasons: [] });
    expect(exportArgs(one, ticked)).toEqual({ prefixes: { g5: "E5" }, newPrefixes: ["E5"] });
    expect(newNumberingText("E5")).toBe(
      "E5 has no codes yet — numbering starts at E5-001. If this study was numbered before (a bundle, an older export), import its INDEX.csv first",
    );
  });

  it("is closed while a field is empty, unchecked, checked for older text, or refused by the backend", () => {
    expect(exportGate(one, form({ g5: "" }, {}), idle).reasons).toEqual(["“Stage 5”: type a prefix"]);
    expect(exportGate(one, form({ g5: "E5" }, {}), idle).reasons).toEqual(["“Stage 5”: checking E5…"]);
    expect(exportGate(one, form({ g5: "E6" }, { g5: check("g5", "E5", true, false) }), idle).enabled).toBe(false);
    const refusal = "\"Stage 5\" (g5) cannot take prefix E1: job x (E1-001) outside this group already holds it";
    const refused = exportGate(one, form({ g5: "E1" }, { g5: check("g5", "E1", false, false, refusal) }), idle);
    expect(refused.reasons).toEqual([`“Stage 5”: ${refusal}`]);
    const failed = exportGate(one, form({ g5: "E5" }, { g5: { state: "error", typed: "E5", message: "boom" } }), idle);
    expect(failed.reasons).toEqual(["“Stage 5”: the check failed — boom"]);
  });

  // NEGATIVE CONTROLS: drop `run.busy` → red at [ctl:busy_disables]; drop `run.reparsing` → red at [ctl:reparse_disables].
  it("is closed while a run or the dialog's re-parse runs", () => {
    const ready = form({ g5: "E5" }, { g5: check("g5", "E5", true, false) });
    expect(exportGate(one, ready, idle).enabled).toBe(true);
    expect(exportGate(one, ready, { busy: true, reparsing: false }).enabled, "[ctl:busy_disables]").toBe(false);
    expect(exportGate(one, ready, { busy: false, reparsing: true }).enabled, "[ctl:reparse_disables]").toBe(false);
  });

  it("is closed while stale jobs exist, until 'Export anyway'", () => {
    const stale = plan([unit("g5", "Stage 5", 3, [], "E5")], 2);
    const c = { g5: check("g5", "E5", true, false) };
    expect(exportGate(stale, form({ g5: "E5" }, c), idle).reasons).toEqual([
      "2 job(s) have stale results: re-parse first, or tick “Export anyway”",
    ]);
    expect(exportGate(stale, form({ g5: "E5" }, c, [], true), idle).enabled).toBe(true);
  });
});

describe("the equal-prefix warning (fork P3 option a)", () => {
  // NEGATIVE CONTROL: add `sharedPrefixWarnings(plan, form)` to `exportGate`'s reasons → red at [ctl:warning_not_gating].
  it("warns when two units take one prefix not every one holds — and never closes Export", () => {
    const p = plan([unit("a", "Stage 5a", 2, [], "E5"), unit("b", "Stage 5b", 1, [], "E5")]);
    const f = form({ a: "E5", b: "E5" }, { a: check("a", "E5", true, true), b: check("b", "E5", true, true) }, ["E5"]);
    const warnings = sharedPrefixWarnings(p, f);
    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toContain("“Stage 5a”, “Stage 5b”");
    expect(exportGate(p, f, idle), "[ctl:warning_not_gating] the export's PrefixShared refusal decides").toEqual({ enabled: true, reasons: [] });
  });

  it("is silent when every taker already holds the prefix (MED-1 a), and ignores fully coded units", () => {
    const p = plan([unit("k", "K salts", 1, [["E4", 2]], "E4"), unit("s", "Solvent", 2, [["E4", 1]], "E4"), unit("c", "Coded", 0, [["E4", 9]])]);
    expect(sharedPrefixWarnings(p, form({ k: "E4", s: "E4" }, {}))).toEqual([]);
    const mixed = plan([unit("k", "K salts", 1, [["E4", 2]], "E4"), unit("n", "New", 2)]);
    expect(sharedPrefixWarnings(mixed, form({ k: "E4", n: "E4" }, {}))).toHaveLength(1);
  });
});

describe("the code import", () => {
  const report = (reserved: string[]): SiSeedReport => ({ inserted: 609, unchanged: 0, reserved_missing_jobs: reserved, prefixes_spanning_roots: [] });

  // NEGATIVE CONTROL: make `needsReservedConfirmation` return false → red at [ctl:reserved_confirm].
  it("asks before writing reserved rows, which are permanent", () => {
    expect(needsReservedConfirmation(report(["j1", "j2"])), "[ctl:reserved_confirm]").toBe(true);
    expect(importGate(report(["j1", "j2"]), false, false), "[ctl:reserved_confirm]").toBe(false);
    expect(importGate(report(["j1", "j2"]), true, false)).toBe(true);
    expect(importGate(report([]), false, false)).toBe(true);
    expect(importGate(report([]), false, true)).toBe(false);
  });

  it("reports inserted, unchanged, reserved ids and prefixes spanning projects", () => {
    const lines = seedReportLines({ inserted: 3, unchanged: 606, reserved_missing_jobs: ["j1"], prefixes_spanning_roots: ["E1"] }, true);
    expect(lines).toEqual([
      "would insert 3 code(s); 606 already stored, unchanged.",
      "1 code(s) belong to jobs not in this database and would be stored as reserved rows (never issued again): j1",
      "Prefixes whose jobs sit under more than one project: E1",
    ]);
  });
});
