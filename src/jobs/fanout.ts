/**
 * The fan-out core (ADR-024 o27.4, o27.5, o27.12): one pure-plus-thin sequence every fan-out calls —
 * **fit → build → create → assign the group → submit or open** — so each per-fan-out guarantee is
 * held (and tested) once, on shared code; the panels have no render tests.
 *
 * - **The target is read once, at the click** (`readTarget`), and that same value goes to the fit and
 *   to the submit or the open. A later change of the select affects only the next click.
 * - **The pre-check** (o27.4.1): `fit(target)` is Rust's `fitted_maxcore`, which fails for a server
 *   that is not a current run target. A failed fit creates nothing ("could not prepare a job for
 *   <target>: …"); the build runs only with the fitted value (rule #9: never a guessed `%maxcore`).
 * - **A refused submit leaves an honest draft** (o27.5): the row is re-read before it is called a
 *   draft, since an `Err` can also come after the persist.
 * - **The stop rule** (o27.5, o27.12.8): a multi-child fan-out goes on only while each child is
 *   queued (here or on the server) or waiting for the slot; the rest are not created (re-opt) or
 *   not submitted (connectivity).
 *
 * Nothing here writes a setting: a fan-out's choice is not `last_run_target` (o27.2). The core calls
 * only its injected dependencies.
 */

import { invoke } from "@tauri-apps/api/core";

import { readMaxcoreMib } from "../memory/fanout-maxcore";
import { submitNotices } from "../memory/preflight";
import type { FittedMaxcore, Job, JobStatus, SubmitResponse } from "../types";

// --- The submit and its outcome (o27.4.4–5, o27.12.5) --------------------------------------------

/**
 * What one child's submit did, from `SubmitOutcome` (`ssh_backend.rs`):
 * - `enqueued` — in the server's queue;
 * - `pending` — `NotClaimed` at `step: "submit"` with `Blocked` or `SlotCheckFailed`: waiting for the
 *   slot (o23) — exactly Rust's `makes_pending` (`ssh_backend.rs`), o27.14.3;
 * - `notOnServer` — any other `NotClaimed`: nothing on the server, Retry in the detail;
 * - `killUserProcesses` — not on the server, and the profile is no run target until a connection test;
 * - `interrupted` — `FailedAfterClaim`: submit interrupted, cancel only;
 * - `unknown` — the reply was lost; the label call decides;
 * - `local` — `submit_job` to this machine (a null answer): in the local queue.
 */
export type ChildOutcome = "enqueued" | "pending" | "notOnServer" | "killUserProcesses" | "interrupted" | "unknown" | "local";

/** The outcome of a `submit_job` answer. Decided on the refusal's **variant** (o23.7), never its text. */
export function classifySubmit(response: SubmitResponse | null): ChildOutcome {
  if (response === null) return "local";
  const o = response.outcome;
  switch (o.outcome) {
    case "enqueued":
      return "enqueued";
    case "not_claimed":
      return o.step === "submit" && (o.refusal.kind === "blocked" || o.refusal.kind === "slot_check_failed")
        ? "pending"
        : "notOnServer";
    case "kill_user_processes":
      return "killUserProcesses";
    case "failed_after_claim":
      return "interrupted";
    case "unknown":
      return "unknown";
  }
}

/** Whether a multi-child fan-out goes on after this outcome (o27.5's stop rule). */
export function keepsGoing(outcome: ChildOutcome): boolean {
  return outcome === "enqueued" || outcome === "pending" || outcome === "local";
}

/** One child's submit: the outcome, and `submitNotices`' three texts (o26.6). */
export interface ChildSubmit {
  outcome: ChildOutcome;
  notices: ReturnType<typeof submitNotices>;
}

/** `submit_job` (`target` null = this machine). */
export type SubmitJob = (id: string, target: string | null) => Promise<SubmitResponse | null>;

const invokeSubmitJob: SubmitJob = (id, target) => invoke<SubmitResponse | null>("submit_job", { id, target });

/**
 * Submit child `id` to `target` (o27.4.4): the outcome and the notices. A refusal (`submit_job`'s
 * `Err`) is **thrown raw** — no message is composed here (o27.12.5); the caller words it.
 */
export async function submitChild(id: string, target: string | null, submit: SubmitJob = invokeSubmitJob): Promise<ChildSubmit> {
  const response = await submit(id, target);
  return { outcome: classifySubmit(response), notices: submitNotices(response) };
}

/** Rust's `fitted_maxcore(target)` (o27.3): errors for an unknown profile or one that is not a run target. */
export function fittedMaxcore(
  target: string | null,
  bridge: { invoke: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> } = { invoke },
): Promise<FittedMaxcore> {
  return bridge.invoke<FittedMaxcore>("fitted_maxcore", { target });
}

// --- The run (o27.4.2) -------------------------------------------------------------------------

/** The run target chosen at the click: `target` as `submit_job` takes it, `name` for people. */
export interface FanoutTarget {
  target: string | null;
  /** The profile's name, or {@link LOCAL_TARGET_NAME}. */
  name: string;
}

export const LOCAL_TARGET_NAME = "this machine";

export interface FanoutDeps {
  /** The fitted `%maxcore` for `target`, MiB (`fittedMaxcore(target).mib`). */
  fit: (target: string | null) => Promise<number>;
  /** Create child `index` from its built input. */
  create: (input: string, index: number) => Promise<Job>;
  /** Move the child into the picked group. */
  assignGroup: (id: string) => Promise<void>;
  /** {@link submitChild}. */
  submit: (id: string, target: string | null) => Promise<ChildSubmit>;
  /** Re-read a child's row (`get_job`). */
  getJob: (id: string) => Promise<Job>;
}

/** How the children run once created. */
export type FanoutRun =
  /** Re-opt: create → assign → submit, child by child; stop at the first that does not keep going. */
  | { kind: "submitEach" }
  /** Connectivity: create every child, report them (`onCreated`, before any submit), assign, then
   *  submit in order under the stop rule — a later child stays a draft. */
  | { kind: "createAllThenSubmit"; onCreated: (jobs: Job[]) => void }
  /** The refines: create → assign → open the child's detail, which submits it (o27.4.3). */
  | { kind: "open"; openAndRun: (id: string, target: string | null) => void };

export interface FanoutPlan {
  /** The select's current value — read **once**, at the start. */
  readTarget: () => FanoutTarget;
  /** Every child input, built with the fitted `%maxcore`; throws (nothing created) on a failed
   *  post-condition. */
  build: (maxcoreMib: number) => string[];
  run: FanoutRun;
}

/** What became of one created child. */
export type ChildResult =
  | { kind: "submitted"; job: Job; submit: ChildSubmit }
  /** `submit_job` threw. `status` is the re-read row's (null when the re-read failed: `reread`). */
  | { kind: "refused"; job: Job; reason: string; status: JobStatus | null; reread: string | null }
  /** Created, never submitted or opened: `reason` says why. */
  | { kind: "draft"; job: Job; reason: string }
  | { kind: "opened"; job: Job };

export type FanoutResult =
  /** Nothing was created: the fit or the build failed. */
  | { kind: "notCreated"; target: FanoutTarget; reason: string }
  | {
      kind: "created";
      target: FanoutTarget;
      maxcoreMib: number;
      children: ChildResult[];
      /** Inputs built but not created (the stop rule, or a failed create). */
      notCreated: number;
      /** A create/assign/open failure that ended the run; null when it ran to its end or stopped by rule. */
      failure: string | null;
    };

/** Why a created child was not submitted (each is named in the report, o27.14.2). */
const STOPPED = "an earlier child of this fan-out did not reach the queue";
const SIBLING_NOT_CREATED = "a sibling could not be created";
const GROUP_FAILED = "the group could not be assigned";
const NOT_OPENED = "its detail could not be opened";

/**
 * Run one fan-out (o27.4.2). Never throws: a failure before the first create is `notCreated`; after
 * it, every created child is reported with what became of it.
 */
export async function runFanout(plan: FanoutPlan, deps: FanoutDeps): Promise<FanoutResult> {
  const target = plan.readTarget();
  let maxcoreMib: number;
  try {
    maxcoreMib = await deps.fit(target.target);
  } catch (e) {
    return { kind: "notCreated", target, reason: `could not prepare a job for ${target.name}: ${String(e)}` };
  }
  let inputs: string[];
  try {
    inputs = plan.build(maxcoreMib);
  } catch (e) {
    return { kind: "notCreated", target, reason: String(e) };
  }

  const children: ChildResult[] = [];
  const done = (failure: string | null): FanoutResult => ({
    kind: "created",
    target,
    maxcoreMib,
    children,
    notCreated: inputs.length - children.length,
    failure,
  });

  /** Submit `job` and record the result; whether the fan-out keeps going. */
  const submitOne = async (job: Job): Promise<boolean> => {
    try {
      const submit = await deps.submit(job.id, target.target);
      children.push({ kind: "submitted", job, submit });
      return keepsGoing(submit.outcome);
    } catch (e) {
      // The refusal may have come after the persist (o27.5): read the row before calling it a draft.
      let status: JobStatus | null = null;
      let reread: string | null = null;
      try {
        status = (await deps.getJob(job.id)).status;
      } catch (r) {
        reread = String(r);
      }
      children.push({ kind: "refused", job, reason: String(e), status, reread });
      return false;
    }
  };

  const run = plan.run;
  if (run.kind === "createAllThenSubmit") {
    const created: Job[] = [];
    for (let i = 0; i < inputs.length; i++) {
      try {
        created.push(await deps.create(inputs[i], i));
      } catch (e) {
        // Every child that exists is reported, so the page can record it (o27.14.4).
        if (created.length > 0) run.onCreated(created);
        for (const job of created) children.push({ kind: "draft", job, reason: SIBLING_NOT_CREATED });
        return done(`could not create child ${i + 1} of ${inputs.length}: ${String(e)}`);
      }
    }
    run.onCreated(created);
    for (const job of created) {
      try {
        await deps.assignGroup(job.id);
      } catch (e) {
        for (const left of created) children.push({ kind: "draft", job: left, reason: GROUP_FAILED });
        return done(`could not move "${job.title}" to the picked group: ${String(e)}`);
      }
    }
    let going = true;
    for (const job of created) {
      if (!going) {
        children.push({ kind: "draft", job, reason: STOPPED });
        continue;
      }
      going = await submitOne(job);
    }
    return done(null);
  }

  for (let i = 0; i < inputs.length; i++) {
    let job: Job;
    try {
      job = await deps.create(inputs[i], i);
    } catch (e) {
      return done(`could not create child ${i + 1} of ${inputs.length}: ${String(e)}`);
    }
    try {
      await deps.assignGroup(job.id);
    } catch (e) {
      children.push({ kind: "draft", job, reason: GROUP_FAILED });
      return done(`could not move "${job.title}" to the picked group: ${String(e)}`);
    }
    if (run.kind === "open") {
      try {
        run.openAndRun(job.id, target.target);
      } catch (e) {
        children.push({ kind: "draft", job, reason: NOT_OPENED });
        return done(`could not open "${job.title}": ${String(e)}`);
      }
      children.push({ kind: "opened", job });
      continue;
    }
    if (!(await submitOne(job))) break;
  }
  return done(null);
}

// --- Messages (o27.5, o27.12.9) ----------------------------------------------------------------

/** o27.5's sentence for a server child left as a draft: why the Jobs table's Run is the wrong exit.
 *  `maxcoreMib` null: the child's `%maxcore` could not be read back (it is then not named). */
export function fittedForSentence(serverName: string, maxcoreMib: number | null): string {
  const p = maxcoreMib === null ? "its %maxcore" : String(maxcoreMib);
  const fitted = maxcoreMib === null ? "" : ` (%maxcore ${maxcoreMib})`;
  return (
    `It was fitted for ${serverName}${fitted} — the Jobs table can only run it locally, ` +
    `where ${p} may not fit; re-run the fan-out instead`
  );
}

/**
 * A navigating refine's child refused before persist, as its detail words it (o27.12.2): the raw
 * refusal, and — for a **server** target, once the re-read row is still a draft — the fitted-for
 * sentence, naming the `%maxcore` the child carries. A local child gets the reason only (o27.12.9);
 * a row that moved on gets its status; a failed re-read leaves the reason alone.
 */
export async function fanoutChildRefusal(
  reason: string,
  target: string | null,
  deps: { getJob: () => Promise<Job>; profileName: (id: string) => Promise<string | null> },
): Promise<string> {
  if (target === null) return reason;
  let job: Job;
  try {
    job = await deps.getJob();
  } catch {
    return reason;
  }
  if (job.status !== "draft") return `${reason} (the job is now ${job.status})`;
  const name = (await deps.profileName(target).catch(() => null)) ?? target;
  return `${reason}. The job is left as a draft. ${fittedForSentence(name, readMaxcoreMib(job.input_content))}`;
}

/**
 * A child left as a draft, in words (o27.5, o27.14.2): its title and why, plus, for a server,
 * {@link fittedForSentence}; a local child gets the reason only (o27.12.9).
 */
export function draftChildMessage(title: string, reason: string, target: FanoutTarget, maxcoreMib: number): string {
  const base = `"${title}" left as a draft: ${reason}`;
  return target.target === null ? base : `${base}. ${fittedForSentence(target.name, maxcoreMib)}`;
}

/**
 * A refused child, in words (o27.5). Re-read as a draft: {@link draftChildMessage}. Re-read as
 * anything else: its actual status. Re-read failed: its state is unknown, said so.
 */
export function refusedChildMessage(
  child: Extract<ChildResult, { kind: "refused" }>,
  target: FanoutTarget,
  maxcoreMib: number,
): string {
  const title = `"${child.job.title}"`;
  if (child.status === null) {
    return `${title}: the submit failed (${child.reason}) and its row could not be re-read (${child.reread ?? "no reason"}) — check its state in the Jobs table`;
  }
  if (child.status !== "draft") {
    return `${title} is ${child.status} although its submit failed: ${child.reason}`;
  }
  return draftChildMessage(child.job.title, child.reason, target, maxcoreMib);
}

/** Every child the run left as it should not stay — refused, or created and never submitted — in
 *  words, each named by its title (o27.14.2). */
export function leftChildMessages(result: Extract<FanoutResult, { kind: "created" }>): string[] {
  const out: string[] = [];
  for (const child of result.children) {
    if (child.kind === "refused") out.push(refusedChildMessage(child, result.target, result.maxcoreMib));
    if (child.kind === "draft") out.push(draftChildMessage(child.job.title, child.reason, result.target, result.maxcoreMib));
  }
  return out;
}

/** The summary's categories, in their order of appearance. */
const SUMMARY_ORDER = [
  "queued",
  "waiting for the slot",
  "not on the server (Retry in its detail)",
  "not on the server (re-run the connection test)",
  "submit interrupted (cancel only)",
  "submit reply lost (the server check decides)",
  "opened",
  "left as a draft",
  "submit failed (see the Jobs table)",
  "not created",
] as const;
type SummaryKey = (typeof SUMMARY_ORDER)[number];

const OUTCOME_KEY: Record<ChildOutcome, SummaryKey> = {
  enqueued: "queued",
  local: "queued",
  pending: "waiting for the slot",
  notOnServer: "not on the server (Retry in its detail)",
  killUserProcesses: "not on the server (re-run the connection test)",
  interrupted: "submit interrupted (cancel only)",
  unknown: "submit reply lost (the server check decides)",
};

function keyOf(child: ChildResult): SummaryKey {
  switch (child.kind) {
    case "submitted":
      return OUTCOME_KEY[child.submit.outcome];
    case "refused":
      return child.status === "draft" ? "left as a draft" : "submit failed (see the Jobs table)";
    case "draft":
      return "left as a draft";
    case "opened":
      return "opened";
  }
}

/** The outcome-counted summary (o27.5), e.g. "2 queued, 1 waiting for the slot, 1 not on the server
 *  (Retry in its detail), 2 not created". Empty categories are left out. */
export function fanoutSummary(result: Extract<FanoutResult, { kind: "created" }>): string {
  const counts = new Map<SummaryKey, number>();
  for (const child of result.children) counts.set(keyOf(child), (counts.get(keyOf(child)) ?? 0) + 1);
  if (result.notCreated > 0) counts.set("not created", result.notCreated);
  return SUMMARY_ORDER.filter((k) => counts.has(k))
    .map((k) => `${counts.get(k)} ${k}`)
    .join(", ");
}

/**
 * The whole report of one run, for a fan-out that submits on its own page: nothing created → the
 * reason and "no job was created"; otherwise the summary, every child left as a draft (or refused)
 * by its title (o27.14.2), and the failure, if any. A run that created a child never says "no job(s) created" (o27.5).
 */
export function fanoutReport(result: FanoutResult): string {
  if (result.kind === "notCreated") return `${result.reason} — no job was created`;
  const parts = [fanoutSummary(result), ...leftChildMessages(result)];
  if (result.failure !== null) parts.push(result.failure);
  return parts.join(". ");
}
