import { describe, expect, it } from "vitest";

import { makeJob } from "./fanout-test-fixtures";
import { runOptTsRefine, type OptTsRefine } from "./fanout-refine";
import type { Job } from "../types";

const SOURCE = makeJob({ id: "src", title: "scan", status: "parsed", input_content: "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 0\nC 0 0 1.8\n*\n" });
const NOTE = "atom 1 (C) lies 1.0e-1 Å from `job:src/scan:1`";

/** One refine whose create returns `child`; `over` replaces any field. */
function refine(child: Job, over: Partial<OptTsRefine> = {}): OptTsRefine {
  return {
    readTarget: () => ({ target: null, name: "this machine" }),
    sourceJobId: "src",
    title: "OptTS — scan",
    seed: { elements: ["N", "C"], xyz_angstrom: [[0, 0, 0], [0, 0, 2]] },
    sourceFrame: { kind: "scan", k: 1 },
    options: {},
    getJob: async () => SOURCE,
    create: async () => child,
    deps: {
      fit: async () => 1600,
      assignGroup: async () => {},
      submit: async () => ({ outcome: "local", notices: { failure: null, notice: null, memoryNotice: null } }),
      getJob: async () => child,
    },
    openAndRun: () => {},
    ...over,
  };
}

const unrecorded = makeJob({ id: "child-1", title: "OptTS — scan", source_note: NOTE });
const recorded = makeJob({ id: "child-1", title: "OptTS — scan", source_ref: "job:src/scan:1", source_job_id: "src" });

describe("runOptTsRefine — a child left unopened keeps its Unrecorded note (ADR-031 §4, L3 verifier LOW-1)", () => {
  // CONTROL: return `fanoutReport(result)` alone → the note is lost at the click → red.
  it("names the note in the report when the group cannot be assigned", async () => {
    const r = refine(unrecorded, { deps: { ...refine(unrecorded).deps, assignGroup: async () => Promise.reject("database is locked") } });
    const text = await runOptTsRefine(r);
    expect(text).toContain("could not move");
    expect(text).toContain(`(“OptTS — scan” створено без джерела: ${NOTE})`);
  });

  it("names the note in the report when the detail cannot be opened", async () => {
    const r = refine(unrecorded, {
      openAndRun: () => {
        throw new Error("no window");
      },
    });
    expect(await runOptTsRefine(r)).toContain(`створено без джерела: ${NOTE}`);
  });

  it("adds nothing for a Recorded child, and opens a clean one with no report", async () => {
    const failing = refine(recorded, { deps: { ...refine(recorded).deps, assignGroup: async () => Promise.reject("database is locked") } });
    expect(await runOptTsRefine(failing)).not.toContain("створено без джерела");
    // The open carries the id and the target only: an Unrecorded child says so on its own card
    // (ADR-031 §8, L4 Part B), no longer in a notice the navigation brings along. CONTROL: pass
    // `unrecordedWarning(made.job)` as a third argument again in `runOptTsRefine` → red.
    const opened: unknown[][] = [];
    expect(await runOptTsRefine(refine(unrecorded, { openAndRun: (...a: unknown[]) => void opened.push(a) }))).toBeNull();
    expect(opened.map((a) => a.length)).toEqual([2]);
    expect(opened[0][0]).toBe("child-1");
  });
});
