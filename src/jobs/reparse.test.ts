import { describe, expect, it } from "vitest";

import type { ReparseOutcome, StaleJob } from "../types";
import { outcomeLine, outcomeSummary, outcomesNeedingAttention, progressLine, staleSummary } from "./reparse";

const job = (over: Partial<StaleJob>): StaleJob => ({
  job_id: "j",
  title: "t",
  status: "parsed",
  reason: "old_parser_version",
  stored_parser_version: 6,
  error_message: null,
  dir_present: true,
  ...over,
});

const outcome = (over: Partial<ReparseOutcome>): ReparseOutcome => ({
  job_id: "j",
  title: "t",
  old_status: "parsed",
  new_status: "parsed",
  result: "parsed",
  error: null,
  ...over,
});

describe("staleSummary", () => {
  it("says there is nothing when the list is empty", () => {
    expect(staleSummary({ parser_version: 7, jobs: [] })).toBe("No stale results: every parsed job is at parser v7.");
  });
  it("counts the two reasons and the jobs that will be skipped", () => {
    const scan = {
      parser_version: 7,
      jobs: [
        job({}),
        job({ reason: "parse_failed", status: "completed", stored_parser_version: null }),
        job({ reason: "parse_failed", status: "completed", dir_present: false }),
      ],
    };
    expect(staleSummary(scan)).toBe(
      "3 jobs to re-parse with parser v7: 1 with results from an older parser, 2 completed with a parse failure; 1 without a job directory on this machine will be skipped.",
    );
  });
});

describe("outcomes", () => {
  const outcomes = [
    outcome({}),
    outcome({ job_id: "s", old_status: "completed", new_status: "completed", result: "no_artifact" }),
    outcome({ job_id: "k", title: "ethane", result: "kept_previous_parse_failed", error: "parse failed: x; previous results kept" }),
    outcome({
      job_id: "g",
      title: "goat",
      result: "kept_previous_no_result",
      error: "the current parser stores no results for this job type (routed away); previous results kept",
    }),
    outcome({ job_id: "m", title: "gone", old_status: "completed", new_status: "completed", result: "skipped", error: "job directory not on this machine: /x" }),
  ];
  it("counts each result that occurred, in a fixed order, under the run's own total", () => {
    expect(outcomeSummary(outcomes)).toBe(
      "This run: 5 jobs — 1 parsed, 1 completed (nothing to parse), 1 kept previous results (re-parse failed), 1 kept previous results (current parser stores none for this job), 1 skipped.",
    );
    expect(outcomeSummary([])).toBe("This run: nothing was re-parsed.");
  });
  it("names the check's count only when the run's own total differs", () => {
    expect(outcomeSummary(outcomes, 5).startsWith("This run: 5 jobs — ")).toBe(true);
    expect(outcomeSummary(outcomes, 3).startsWith("This run: 5 jobs (the check listed 3) — ")).toBe(true);
  });
  it("lists every job that did not end cleanly — a kept parsed job is never hidden", () => {
    expect(outcomesNeedingAttention(outcomes).map((o) => o.job_id)).toEqual(["k", "g", "m"]);
  });
  it("words a kept job by its reason: a routed-away job does not read 'failed'", () => {
    expect(outcomeLine(outcomes[3])).toBe(
      "goat (parsed) — kept previous results (current parser stores none for this job): the current parser stores no results for this job type (routed away); previous results kept",
    );
    expect(outcomeLine(outcomes[3])).not.toMatch(/fail/);
  });
  it("words progress as k of N", () => {
    expect(progressLine({ done: 12, total: 650, job_id: "x", title: "ethane" })).toBe("Re-parsing 12 of 650: ethane");
  });
  it("words one outcome with its status change and reason", () => {
    expect(outcomeLine(outcome({ title: "K+", old_status: "completed", new_status: "parsed" }))).toBe("K+ (completed → parsed) — parsed");
    expect(outcomeLine(outcomes[2])).toBe("ethane (parsed) — kept previous results (re-parse failed): parse failed: x; previous results kept");
  });
});
