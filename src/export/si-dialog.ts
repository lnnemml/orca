/**
 * The "For SI…" dialog's pure logic (ADR-021 B12 amendment, Part B): what each unit's prefix field
 * starts with, when the Export button is enabled and why not, the equal-prefix warning, the new-
 * numbering ticks, and the text of the reports. No IPC here — `SiExportDialog.tsx` wires it.
 *
 * **Who decides.** Every rule that can refuse an export is the backend's: the per-unit rule comes
 * back from `si_check_prefix` (the export's own `check_candidate`), and the export re-validates
 * everything in its own transaction. The dialog adds only:
 * - the **new-numbering tick** — the explicit yes HIGH-1 requires, per prefix the backend marks `new`;
 * - the **equal-prefix warning** (fork P3 option a) — computed here from `UnitPlan.held`, shown,
 *   and **never** a reason to disable Export: the export's `PrefixShared` refusal is authoritative
 *   and is shown verbatim, so a TS copy that drifts can never block a valid export.
 */
import type { SiExportReport, SiPlan, SiPrefixCheck, SiProposalReason, SiSeedReport, SiUnitPlan } from "../types";

/** The backend's refusal of a second SI run (`si_export_run::SI_RUN_REFUSAL`), for recognising it. */
export const SI_RUN_REFUSAL = "an SI export or a code import is already running; wait for it to finish";

/** Shown when the exported group is not a project root (item 2: the first export fixes a prefix). */
export const ROOT_HINT = "Export the project root to number a whole study";

/** The new-numbering tick's text, per prefix (ADR-021 B12 amendment, item 2, HIGH-1). */
export function newNumberingText(prefix: string): string {
  return (
    `${prefix} has no codes yet — numbering starts at ${prefix}-001. ` +
    "If this study was numbered before (a bundle, an older export), import its INDEX.csv first"
  );
}

/** A prefix as typed, upper-cased the way the backend does it (`to_ascii_uppercase`: ASCII only). */
export function upperCasePrefix(raw: string): string {
  return raw.replace(/[a-z]/g, (c) => c.toUpperCase());
}

/** The units that get a prefix field: those with an uncoded job. A prefix for a fully coded unit is
 *  ignored by the export (item 2), so none is asked for. */
export function editableUnits(plan: SiPlan): SiUnitPlan[] {
  return plan.units.filter((u) => u.uncoded > 0);
}

/** Each editable unit's field when the plan loads: the proposal, or empty (the user types one). */
export function initialPrefixes(plan: SiPlan): Record<string, string> {
  const text: Record<string, string> = {};
  for (const u of editableUnits(plan)) text[u.unit_id] = u.proposal?.prefix ?? "";
  return text;
}

/** Why the proposal is what it is (or why there is none). */
export function proposalReasonText(reason: SiProposalReason): string {
  switch (reason.kind) {
    case "most_used":
      return `the prefix most used by this group's ${reason.count} coded job(s)`;
    case "from_group_name":
      return "E + the first number in the group's name";
    case "no_digits_in_name":
      return "no proposal: the group's name has no number — type a prefix";
    case "from_group_name_too_long":
      return `no proposal: ${reason.candidate} is longer than 8 characters — type a prefix`;
    case "from_group_name_not_allowed":
      return `no proposal: ${reason.prefix} is held by job ${reason.blocked_by_job} outside this group — type a prefix`;
  }
}

/** Where a unit's typed-prefix check stands. A `done` check answers for `check.typed` only. */
export type CheckState =
  | { state: "checking"; typed: string }
  | { state: "done"; check: SiPrefixCheck }
  | { state: "error"; typed: string; message: string };

/** What the user has set in the dialog. */
export interface SiForm {
  /** unit id → the field's text (already upper-cased). */
  text: Readonly<Record<string, string>>;
  /** unit id → its check. */
  checks: Readonly<Record<string, CheckState | undefined>>;
  /** The prefixes whose new-numbering tick is set. */
  ticked: ReadonlySet<string>;
  /** "Export anyway" despite stale results (`allow_stale`). */
  allowStale: boolean;
}

/** The check of `unitId` if it answers for the text now in its field. */
export function currentCheck(form: SiForm, unitId: string): SiPrefixCheck | null {
  const c = form.checks[unitId];
  return c?.state === "done" && c.check.typed === (form.text[unitId] ?? "") ? c.check : null;
}

/** The prefixes that would start a new numbering: each needs its tick (backend's `new`, current). */
export function newPrefixesNeeded(plan: SiPlan, form: SiForm): string[] {
  const out = new Set<string>();
  for (const u of editableUnits(plan)) {
    const c = currentCheck(form, u.unit_id);
    if (c?.allowed && c.new && c.prefix) out.add(c.prefix);
  }
  return [...out].sort();
}

/** The equal-prefix warning (fork P3 option a): two or more units given one prefix that not every
 *  one of them already holds. **A warning only — never part of {@link exportGate}.** */
export function sharedPrefixWarnings(plan: SiPlan, form: SiForm): string[] {
  const byPrefix = new Map<string, SiUnitPlan[]>();
  for (const u of editableUnits(plan)) {
    const p = form.text[u.unit_id] ?? "";
    if (p === "") continue;
    byPrefix.set(p, [...(byPrefix.get(p) ?? []), u]);
  }
  const warnings: string[] = [];
  for (const [p, units] of byPrefix) {
    if (units.length < 2) continue;
    if (units.every((u) => u.held.some((h) => h.prefix === p))) continue;
    warnings.push(
      `${p} is given to ${units.map((u) => `“${u.name}”`).join(", ")}, and not every one of them already holds it: ` +
        "the export will refuse two groups on one prefix",
    );
  }
  return warnings;
}

/** Whether the Export button is enabled, and every reason it is not. */
export interface Gate {
  enabled: boolean;
  reasons: string[];
}

/** What is running that blocks a new export. */
export interface RunState {
  /** An SI export or code import this window started is running (`si-run` store). */
  busy: boolean;
  /** The re-parse this dialog started is running. */
  reparsing: boolean;
}

/**
 * The Export button's gate. Disabled while a run or the dialog's re-parse runs; while stale jobs
 * exist and "Export anyway" is off; while an editable unit has no prefix, an unanswered or failed
 * check, or the backend's check says it may not take it; and while a new numbering is not ticked.
 * The equal-prefix warning is **not** here (P3).
 */
export function exportGate(plan: SiPlan, form: SiForm, run: RunState): Gate {
  const reasons: string[] = [];
  if (run.busy) reasons.push("an SI export or a code import is running");
  if (run.reparsing) reasons.push("the re-parse started here is running");
  if (plan.stale.length > 0 && !form.allowStale) {
    reasons.push(`${plan.stale.length} job(s) have stale results: re-parse first, or tick “Export anyway”`);
  }
  for (const u of editableUnits(plan)) {
    const typed = form.text[u.unit_id] ?? "";
    const c = form.checks[u.unit_id];
    if (typed === "") {
      reasons.push(`“${u.name}”: type a prefix`);
    } else if (c?.state === "error" && c.typed === typed) {
      reasons.push(`“${u.name}”: the check failed — ${c.message}`);
    } else {
      const check = currentCheck(form, u.unit_id);
      if (check === null) reasons.push(`“${u.name}”: checking ${typed}…`);
      else if (!check.allowed) reasons.push(`“${u.name}”: ${check.refusal ?? `${typed} is not allowed`}`);
    }
  }
  for (const p of newPrefixesNeeded(plan, form)) {
    if (!form.ticked.has(p)) reasons.push(`${p}: tick the new numbering`);
  }
  return { enabled: reasons.length === 0, reasons };
}

/** What `export_group_si` is sent: a prefix per editable unit; the ticks of the new prefixes it
 *  would start (a stale tick is not sent). */
export function exportArgs(plan: SiPlan, form: SiForm): { prefixes: Record<string, string>; newPrefixes: string[] } {
  const prefixes: Record<string, string> = {};
  for (const u of editableUnits(plan)) prefixes[u.unit_id] = form.text[u.unit_id] ?? "";
  const newPrefixes = newPrefixesNeeded(plan, form).filter((p) => form.ticked.has(p));
  return { prefixes, newPrefixes };
}

/** A unit's "coded" line: the counts and the prefixes its coded jobs hold. */
export function unitCountsText(u: SiUnitPlan): string {
  const held = u.held.map((h) => `${h.prefix} ×${h.count}`).join(", ");
  return `${u.codable} codable, ${u.coded} coded${held ? ` (${held})` : ""}, ${u.uncoded} without a code`;
}

/** The result of an export, as the dialog shows it. */
export function exportResultText(r: SiExportReport): string {
  const lines = [
    `Exported to:\n${r.export_dir}`,
    `${r.coded} calculation(s) in INDEX.csv, ${r.new_codes.length} new code(s)` +
      (r.new_codes.length > 0 ? ` (${r.new_codes[0].code} … ${r.new_codes[r.new_codes.length - 1].code})` : "") +
      `, ${r.geometries} optimised geometr${r.geometries === 1 ? "y" : "ies"} in SI_geometries/.`,
  ];
  if (r.skipped_live > 0) lines.push(`${r.skipped_live} running or queued job(s): coded, no files.`);
  if (r.no_job_dir > 0) lines.push(`${r.no_job_dir} job(s) without a job directory: coded, no files.`);
  if (r.stale_without_geometry.length > 0) {
    lines.push(`Not assessed for SI_geometries (stale results): ${r.stale_without_geometry.join(", ")}.`);
  }
  return lines.join("\n");
}

/** A code import's report, dry run or real (item 2, Seeding). */
export function seedReportLines(r: SiSeedReport, dryRun: boolean): string[] {
  const verb = dryRun ? "would insert" : "inserted";
  const lines = [`${verb} ${r.inserted} code(s); ${r.unchanged} already stored, unchanged.`];
  if (r.reserved_missing_jobs.length > 0) {
    lines.push(
      `${r.reserved_missing_jobs.length} code(s) belong to jobs not in this database and ${dryRun ? "would be" : "were"} ` +
        `stored as reserved rows (never issued again): ${r.reserved_missing_jobs.join(", ")}`,
    );
  }
  if (r.prefixes_spanning_roots.length > 0) {
    lines.push(`Prefixes whose jobs sit under more than one project: ${r.prefixes_spanning_roots.join(", ")}`);
  }
  return lines;
}

/** Reserved rows are permanent: the real import needs an explicit confirmation when there are any. */
export function needsReservedConfirmation(dry: SiSeedReport): boolean {
  return dry.reserved_missing_jobs.length > 0;
}

/** Whether the real import may run after its dry run. */
export function importGate(dry: SiSeedReport, reservedConfirmed: boolean, busy: boolean): boolean {
  return !busy && (!needsReservedConfirmation(dry) || reservedConfirmed);
}
