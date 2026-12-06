/**
 * Re-parse of existing jobs (W1-P Part B): the pure text of Settings → "Results parser". The dry
 * run (`list_stale_parse_jobs`) is summarised before anything runs; the run's outcomes
 * (`reparse_stale_jobs`) are counted per result, and every job that did not end cleanly is listed
 * with its reason — a parsed job whose re-parse now fails is reported, never hidden.
 */
import type { ReparseOutcome, ReparseProgress, ReparseResult, StaleScan } from "../types";

/** One line on what the re-parse would touch. */
export function staleSummary(scan: StaleScan): string {
  const n = scan.jobs.length;
  if (n === 0) return `No stale results: every parsed job is at parser v${scan.parser_version}.`;
  const old = scan.jobs.filter((j) => j.reason === "old_parser_version").length;
  const failed = n - old;
  const missing = scan.jobs.filter((j) => !j.dir_present).length;
  const parts = [
    `${n} job${n === 1 ? "" : "s"} to re-parse with parser v${scan.parser_version}`,
    `${old} with results from an older parser`,
    `${failed} completed with a parse failure`,
  ];
  const tail = missing > 0 ? `; ${missing} without a job directory on this machine will be skipped` : "";
  return `${parts[0]}: ${parts[1]}, ${parts[2]}${tail}.`;
}

/** The order and words of the per-result counts. */
const RESULT_LABEL: Record<ReparseResult, string> = {
  parsed: "parsed",
  no_artifact: "completed (nothing to parse)",
  failed: "still failing",
  kept_previous_parse_failed: "kept previous results (re-parse failed)",
  kept_previous_no_result: "kept previous results (current parser stores none for this job)",
  skipped: "skipped",
  error: "error",
};

/** The `reparse:progress` event name (`commands::reparse::REPARSE_PROGRESS_EVENT`). */
export const REPARSE_PROGRESS_EVENT = "reparse:progress";

/** "Re-parsing 12 of 650: <title>". */
export function progressLine(p: ReparseProgress): string {
  return `Re-parsing ${p.done} of ${p.total}: ${p.title}`;
}

/** "This run: N jobs — a parsed, b still failing, …" — the RUN's own total (it re-lists the stale
 * jobs when it starts, so it can differ from the check's count, which is named when it does), then
 * only the results that occurred, in a fixed order. */
export function outcomeSummary(outcomes: readonly ReparseOutcome[], listedByCheck?: number): string {
  if (outcomes.length === 0) return "This run: nothing was re-parsed.";
  const counts = (Object.keys(RESULT_LABEL) as ReparseResult[])
    .map((r) => [r, outcomes.filter((o) => o.result === r).length] as const)
    .filter(([, c]) => c > 0)
    .map(([r, c]) => `${c} ${RESULT_LABEL[r]}`);
  const n = outcomes.length;
  const differs = listedByCheck !== undefined && listedByCheck !== n ? ` (the check listed ${listedByCheck})` : "";
  return `This run: ${n} job${n === 1 ? "" : "s"}${differs} — ${counts.join(", ")}.`;
}

/** The outcomes Anton should read: everything but a clean `parsed` / `no_artifact`. */
export function outcomesNeedingAttention(outcomes: readonly ReparseOutcome[]): ReparseOutcome[] {
  return outcomes.filter((o) => o.result !== "parsed" && o.result !== "no_artifact");
}

/** One outcome as a line: title, the status change and the reason. */
export function outcomeLine(o: ReparseOutcome): string {
  const change = o.old_status === o.new_status ? o.new_status : `${o.old_status} → ${o.new_status}`;
  return `${o.title} (${change}) — ${RESULT_LABEL[o.result]}${o.error ? `: ${o.error}` : ""}`;
}
