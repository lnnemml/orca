import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";

import {
  classifySubmit,
  fanoutReport,
  fanoutSummary,
  refusedChildMessage,
  runFanout,
  submitChild,
  type ChildOutcome,
  type ChildResult,
  type FanoutDeps,
  type FanoutPlan,
  type FanoutResult,
  type FanoutRun,
  type FanoutTarget,
} from "./fanout";
import { makeJob, OUTCOMES, submitResponse } from "./fanout-test-fixtures";
import type { Job, JobStatus } from "../types";

const UNI: FanoutTarget = { target: "uni", name: "uni" };
const LOCAL: FanoutTarget = { target: null, name: "this machine" };
const UNI_P = 2300;
const LOCAL_P = 1600;

afterEach(() => vi.mocked(invoke).mockReset());

describe("classifySubmit (o27.4.5)", () => {
  // CONTROLS: decide `pending` on the refusal's text (/slot/) instead of its variant → the
  // `slotWordsOther` case reads pending → red; drop the `step === "submit"` check (o27.14.3, Rust's
  // `makes_pending`) → the prepare-step slot check reads pending → red.
  it("maps every SubmitOutcome onto the fan-out's outcomes, by variant", () => {
    const cases: [ChildOutcome, ReturnType<typeof submitResponse> | null][] = [
      ["enqueued", submitResponse(OUTCOMES.enqueued)],
      ["pending", submitResponse(OUTCOMES.blocked)],
      ["pending", submitResponse(OUTCOMES.slotCheckFailed)],
      ["notOnServer", submitResponse(OUTCOMES.slotCheckFailedAtPrepare)],
      ["notOnServer", submitResponse(OUTCOMES.lockBusy)],
      ["notOnServer", submitResponse(OUTCOMES.unreachable)],
      ["notOnServer", submitResponse(OUTCOMES.slotWordsOther)],
      ["killUserProcesses", submitResponse(OUTCOMES.kup)],
      ["interrupted", submitResponse(OUTCOMES.failedAfterClaim)],
      ["unknown", submitResponse(OUTCOMES.unknown)],
      ["local", null],
    ];
    for (const [expected, response] of cases) {
      expect(classifySubmit(response), JSON.stringify(response?.outcome ?? null)).toBe(expected);
    }
  });
});

describe("submitChild (o27.4.4, o27.12.5)", () => {
  it("submits to the given target and returns the outcome with submitNotices' texts", async () => {
    const submit = vi.fn(async () => submitResponse(OUTCOMES.blocked, { memory_notice: "⚠ RAM" }));
    const r = await submitChild("c1", "uni", submit);
    expect(submit).toHaveBeenCalledWith("c1", "uni");
    expect(r.outcome).toBe("pending");
    expect(r.notices).toEqual({ failure: "not submitted", notice: expect.stringContaining("%pal"), memoryNotice: "⚠ RAM" });
    expect(await submitChild("c2", null, async () => null)).toEqual({
      outcome: "local",
      notices: { failure: null, notice: null, memoryNotice: null },
    });
  });

  it("throws the raw refusal and composes no message", async () => {
    const refusal = "server profile uni is not a run target: not verified";
    await expect(
      submitChild("c1", "uni", async () => {
        throw refusal;
      }),
    ).rejects.toBe(refusal);
  });
});

// --- runFanout ---------------------------------------------------------------------------------

type Script = ChildOutcome | { throws: string; reread: JobStatus | { fails: string } };

/** A recording world: the select's current value, scripted submit outcomes per child, the log. */
function world(opts: {
  select: FanoutTarget;
  outcomes?: Script[];
  fit?: number | Error;
  selectDuringFit?: FanoutTarget;
  createFails?: number;
  assignFails?: string;
}) {
  const log: string[] = [];
  const state = { select: opts.select, reads: 0 };
  const built: string[][] = [];
  const jobs = new Map<string, Job>();
  const deps: FanoutDeps = {
    fit: async (target) => {
      log.push(`fit ${target}`);
      if (opts.selectDuringFit) state.select = opts.selectDuringFit; // the user changes the select mid-await
      if (opts.fit instanceof Error) throw opts.fit;
      return opts.fit ?? UNI_P;
    },
    create: async (input, i) => {
      log.push(`create ${i}`);
      if (opts.createFails === i) throw new Error("disk full");
      const job = makeJob({ id: `c${i}`, title: `child ${i}`, input_content: input });
      jobs.set(job.id, job);
      return job;
    },
    assignGroup: async (id) => {
      log.push(`assign ${id}`);
      if (opts.assignFails === id) throw new Error("no such group");
    },
    submit: async (id, target) => {
      log.push(`submit ${id} ${target}`);
      const i = Number(id.slice(1));
      const s = opts.outcomes?.[i] ?? "enqueued";
      if (typeof s === "string") return { outcome: s, notices: { failure: null, notice: null, memoryNotice: null } };
      throw s.throws;
    },
    getJob: async (id) => {
      log.push(`getJob ${id}`);
      const i = Number(id.slice(1));
      const s = opts.outcomes?.[i];
      if (s === undefined || typeof s === "string") throw new Error("no re-read scripted");
      if (typeof s.reread !== "string") throw new Error(s.reread.fails);
      return makeJob({ ...jobs.get(id), status: s.reread });
    },
  };
  const plan = (n: number, run: FanoutRun): FanoutPlan => ({
    readTarget: () => {
      state.reads += 1;
      return state.select;
    },
    build: (mib) => {
      const inputs = Array.from({ length: n }, (_, i) => `! r2SCAN-3c Opt\n%maxcore ${mib}\n* xyz 0 1\nH 0 0 ${i}\n*\n`);
      built.push(inputs);
      return inputs;
    },
    run,
  });
  return { deps, plan, log, state, built };
}

const created = (r: FanoutResult) => {
  if (r.kind !== "created") throw new Error(`expected created, got ${JSON.stringify(r)}`);
  return r;
};
const kinds = (children: ChildResult[]) =>
  children.map((c) => (c.kind === "submitted" ? `${c.job.id}:${c.submit.outcome}` : `${c.job.id}:${c.kind}`));

describe("runFanout: the target is captured once and reaches both the fit and the submit (o27.2, o27.4)", () => {
  // CONTROLS: hard-code `target: null` in the submit → `submit c0 null` → red; read the select again
  // after the fit's await (`plan.readTarget()` a second time) → the changed value `null` reaches the
  // submit, and `reads` is 2 → red.
  it("submits each child to the server chosen at the click, with that server's fitted value", async () => {
    const w = world({ select: UNI, selectDuringFit: LOCAL });
    const r = created(await runFanout(w.plan(2, { kind: "submitEach" }), w.deps));
    expect(w.state.reads, "the select is read once").toBe(1);
    expect(w.log.filter((l) => l.startsWith("fit") || l.startsWith("submit"))).toEqual(["fit uni", "submit c0 uni", "submit c1 uni"]);
    expect(w.built[0].every((input) => input.includes(`%maxcore ${UNI_P}\n`))).toBe(true);
    expect(r.maxcoreMib).toBe(UNI_P);
    expect(r.target).toEqual(UNI);
  });

  it("opens a refine's child with the same captured target (the detail submits it)", async () => {
    const w = world({ select: UNI, selectDuringFit: LOCAL });
    const opened: [string, string | null][] = [];
    const r = created(
      await runFanout(w.plan(1, { kind: "open", openAndRun: (id, target) => opened.push([id, target]) }), w.deps),
    );
    expect(opened).toEqual([["c0", "uni"]]);
    expect(w.log).toEqual(["fit uni", "create 0", "assign c0"]);
    expect(kinds(r.children)).toEqual(["c0:opened"]);
  });

  it("a local fan-out fits and submits for this machine", async () => {
    const w = world({ select: LOCAL, fit: LOCAL_P, outcomes: ["local", "local", "local"] });
    const r = created(await runFanout(w.plan(3, { kind: "submitEach" }), w.deps));
    expect(w.log.filter((l) => l.startsWith("fit") || l.startsWith("submit"))).toEqual(["fit null", "submit c0 null", "submit c1 null", "submit c2 null"]);
    expect(fanoutSummary(r)).toBe("3 queued");
  });

  it("never calls anything but its injected dependencies — no settings write, no last_run_target (o27.2)", async () => {
    const w = world({ select: UNI, outcomes: ["enqueued", "pending"] });
    await runFanout(w.plan(2, { kind: "createAllThenSubmit", onCreated: () => {} }), w.deps);
    await runFanout(w.plan(1, { kind: "open", openAndRun: () => {} }), w.deps);
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  });
});

describe("runFanout: the pre-check creates nothing on a failed fit or build (o27.4.1)", () => {
  it("a failed fit refuses with no job created", async () => {
    const w = world({ select: UNI, fit: new Error("server profile uni is not a run target: not verified") });
    const r = await runFanout(w.plan(3, { kind: "submitEach" }), w.deps);
    expect(r).toEqual({
      kind: "notCreated",
      target: UNI,
      reason: "could not prepare a job for uni: Error: server profile uni is not a run target: not verified",
    });
    expect(w.built).toEqual([]);
    expect(w.log).toEqual(["fit uni"]);
    expect(fanoutReport(r)).toMatch(/no job was created$/);
  });

  it("a failed build (a post-condition) refuses with no job created", async () => {
    const w = world({ select: UNI });
    const plan = { ...w.plan(2, { kind: "submitEach" }), build: () => { throw new Error("re-opt: emitted child charge/multiplicity (0 1) does not match source (-1 1)"); } };
    const r = await runFanout(plan, w.deps);
    expect(r.kind).toBe("notCreated");
    expect(w.log).toEqual(["fit uni"]);
  });
});

describe("runFanout: re-opt stops at the first child that is neither queued nor waiting (o27.5)", () => {
  // CONTROL: carry on past a bad outcome (ignore `keepsGoing`) → c3 and c4 are created and submitted → red.
  it("creates and submits until a child is not on the server; the rest are not created", async () => {
    const w = world({ select: UNI, outcomes: ["enqueued", "pending", "notOnServer", "enqueued", "enqueued"] });
    const r = created(await runFanout(w.plan(5, { kind: "submitEach" }), w.deps));
    expect(kinds(r.children)).toEqual(["c0:enqueued", "c1:pending", "c2:notOnServer"]);
    expect(r.notCreated).toBe(2);
    expect(w.log.filter((l) => l.startsWith("create"))).toEqual(["create 0", "create 1", "create 2"]);
    expect(fanoutSummary(r)).toBe("1 queued, 1 waiting for the slot, 1 not on the server (Retry in its detail), 2 not created");
  });

  for (const stop of ["killUserProcesses", "interrupted", "unknown"] as const) {
    it(`stops after ${stop}`, async () => {
      const w = world({ select: UNI, outcomes: ["enqueued", stop, "enqueued"] });
      const r = created(await runFanout(w.plan(3, { kind: "submitEach" }), w.deps));
      expect(kinds(r.children)).toEqual(["c0:enqueued", `c1:${stop}`]);
      expect(r.notCreated).toBe(1);
    });
  }
});

describe("runFanout: a refused submit leaves an honest draft, re-read first (o27.5)", () => {
  const REFUSAL = "server profile uni is not a run target: not verified";

  // CONTROL: drop the re-read (take the refused child as `draft` unread) → the second case's
  // `queued` is reported as a draft → red.
  it("re-reads the row, and names a draft only when the row is one", async () => {
    const w = world({ select: UNI, outcomes: ["enqueued", { throws: REFUSAL, reread: "draft" }, "enqueued"] });
    const r = created(await runFanout(w.plan(3, { kind: "submitEach" }), w.deps));
    expect(w.log).toContain("getJob c1");
    expect(r.children[1]).toMatchObject({ kind: "refused", reason: REFUSAL, status: "draft", reread: null });
    expect(r.notCreated).toBe(1);

    const after = world({ select: UNI, outcomes: [{ throws: "database is locked", reread: "queued" }] });
    const q = created(await runFanout(after.plan(1, { kind: "submitEach" }), after.deps));
    expect(q.children[0]).toMatchObject({ kind: "refused", status: "queued" });
    expect(fanoutReport(q)).toContain('"child 0" is queued although its submit failed: database is locked');
    expect(fanoutReport(q)).not.toContain("left as a draft");
  });

  it("says the state is unknown when the re-read fails", async () => {
    const w = world({ select: UNI, outcomes: [{ throws: REFUSAL, reread: { fails: "no such job" } }] });
    const r = created(await runFanout(w.plan(1, { kind: "submitEach" }), w.deps));
    expect(r.children[0]).toMatchObject({ kind: "refused", status: null });
    expect(fanoutReport(r)).toContain("could not be re-read");
    expect(fanoutReport(r)).not.toContain("left as a draft");
  });
});

describe("runFanout: connectivity (o27.5, o27.12.8)", () => {
  const conn = (outcomes: Script[]) => {
    const w = world({ select: UNI, outcomes });
    const reported: string[][] = [];
    const plan = w.plan(2, {
      kind: "createAllThenSubmit",
      onCreated: (jobs) => {
        w.log.push("onCreated");
        reported.push(jobs.map((j) => j.id));
      },
    });
    return { w, plan, reported };
  };

  // CONTROL: report the ids after the submits (move `onCreated` below them) → the order is red.
  it("reports both child ids right after they are created, before any submit", async () => {
    const { w, plan, reported } = conn(["enqueued", "enqueued"]);
    const r = created(await runFanout(plan, w.deps));
    expect(reported).toEqual([["c0", "c1"]]);
    expect(w.log).toEqual(["fit uni", "create 0", "create 1", "onCreated", "assign c0", "assign c1", "submit c0 uni", "submit c1 uni"]);
    expect(kinds(r.children)).toEqual(["c0:enqueued", "c1:enqueued"]);
  });

  it("submits backward after a forward that is waiting for the slot", async () => {
    const { w, plan } = conn(["pending", "enqueued"]);
    const r = created(await runFanout(plan, w.deps));
    expect(kinds(r.children)).toEqual(["c0:pending", "c1:enqueued"]);
  });

  // CONTROL: submit backward whatever forward did → `submit c1` appears → red.
  it("never submits backward after a refused or not-on-the-server forward; both are named", async () => {
    const cases: [Script, string][] = [
      [{ throws: "server profile uni is not a run target: not verified", reread: "draft" }, "2 left as a draft"],
      ["notOnServer", "1 not on the server (Retry in its detail), 1 left as a draft"],
    ];
    for (const [forward, summary] of cases) {
      const { w, plan } = conn([forward, "enqueued"]);
      const r = created(await runFanout(plan, w.deps));
      expect(w.log.filter((l) => l.startsWith("submit")), JSON.stringify(forward)).toEqual(["submit c0 uni"]);
      expect(r.children[1]).toMatchObject({ kind: "draft", job: { id: "c1" } });
      expect(r.notCreated).toBe(0);
      const report = fanoutReport(r);
      expect(report.startsWith(summary), report).toBe(true);
      expect(report).not.toMatch(/no jobs? (was |were )?created/i);
    }
  });
});

describe("every child a fan-out leaves is recorded and named (o27.14.2, o27.14.4)", () => {
  // CONTROL (F4): drop the `onCreated` on the create-failure path → nothing is recorded → red.
  it("connectivity records the forward child when the backward create fails", async () => {
    const w = world({ select: UNI, createFails: 1 });
    const reported: string[][] = [];
    const r = created(
      await runFanout(w.plan(2, { kind: "createAllThenSubmit", onCreated: (jobs) => reported.push(jobs.map((j) => j.id)) }), w.deps),
    );
    expect(reported).toEqual([["c0"]]);
    expect(kinds(r.children)).toEqual(["c0:draft"]);
    expect(r.notCreated).toBe(1);
    expect(w.log.some((l) => l.startsWith("submit"))).toBe(false);
    expect(fanoutReport(r)).toContain('"child 0" left as a draft: a sibling could not be created. It was fitted for uni (%maxcore 2300)');
    expect(fanoutReport(r)).toContain("could not create child 2 of 2: Error: disk full");
  });

  // CONTROL (F2): name only refused children (counts alone for the rest) → each of these goes red.
  it("names connectivity's held-back backward child, with the fitted-for sentence", async () => {
    const w = world({ select: UNI, outcomes: ["notOnServer", "enqueued"] });
    const r = created(await runFanout(w.plan(2, { kind: "createAllThenSubmit", onCreated: () => {} }), w.deps));
    expect(fanoutReport(r)).toContain(
      '"child 1" left as a draft: an earlier child of this fan-out did not reach the queue. It was fitted for uni (%maxcore 2300)',
    );
  });

  it("names a child whose group assignment failed, and the children left by it", async () => {
    const reopt = world({ select: UNI, assignFails: "c1" });
    const r = created(await runFanout(reopt.plan(3, { kind: "submitEach" }), reopt.deps));
    expect(kinds(r.children)).toEqual(["c0:enqueued", "c1:draft"]);
    expect(fanoutReport(r)).toContain('"child 1" left as a draft: the group could not be assigned. It was fitted for uni');
    expect(fanoutReport(r)).toContain("1 queued, 1 left as a draft, 1 not created");

    const conn = world({ select: LOCAL, fit: LOCAL_P, assignFails: "c0" });
    const c = created(await runFanout(conn.plan(2, { kind: "createAllThenSubmit", onCreated: () => {} }), conn.deps));
    const report = fanoutReport(c);
    expect(report).toContain('"child 0" left as a draft: the group could not be assigned');
    expect(report).toContain('"child 1" left as a draft: the group could not be assigned');
    expect(report, "a local draft gets the reason only").not.toContain("fitted for");
  });
});

describe("the messages (o27.5, o27.12.9)", () => {
  const refused = (status: JobStatus | null) =>
    ({ kind: "refused", job: makeJob({ title: "re-opt #2 — GOAT" }), reason: "profile not verified", status, reread: null }) as const;

  it("a server child left as a draft names its title, the reason and where it was fitted", () => {
    expect(refusedChildMessage(refused("draft"), UNI, UNI_P)).toBe(
      '"re-opt #2 — GOAT" left as a draft: profile not verified. It was fitted for uni (%maxcore 2300) — the Jobs ' +
        "table can only run it locally, where 2300 may not fit; re-run the fan-out instead",
    );
  });

  // CONTROL: give a local child the "fitted for" sentence too → red.
  it("a local child left as a draft gets the reason only", () => {
    const m = refusedChildMessage(refused("draft"), LOCAL, LOCAL_P);
    expect(m).toBe('"re-opt #2 — GOAT" left as a draft: profile not verified');
    expect(m).not.toContain("fitted for");
  });

  // CONTROL: word a created run with the old "Re-opt fan-out aborted (no jobs created)" → red.
  it("a run that created a child never says no job was created", () => {
    const r: FanoutResult = {
      kind: "created",
      target: UNI,
      maxcoreMib: UNI_P,
      children: [refused("draft")],
      notCreated: 2,
      failure: null,
    };
    const report = fanoutReport(r);
    expect(report).toContain("1 left as a draft, 2 not created");
    expect(report).toContain("fitted for uni (%maxcore 2300)");
    expect(report).not.toMatch(/no jobs? (was |were )?created/i);
  });
});
