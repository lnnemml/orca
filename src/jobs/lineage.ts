/**
 * Geometry lineage at the derived-create sites (ADR-031 §4, unit L3): the typed `create_optts_job`
 * call, the frame each panel claims, and the one-line warning when a create comes back without a
 * recorded source.
 *
 * - **`createOptTsJob` is the only caller of `create_optts_job`** (a source-scan test pins it).
 *   `invoke`'s arguments are untyped, so a forgotten `sourceFrame` would fail only at run time (Tauri
 *   refuses a missing argument); this wrapper makes it a compile error.
 * - **`SourceFrame` mirrors Rust's `lineage::SourceFrame`** (`#[serde(tag = "kind", rename_all =
 *   "snake_case", deny_unknown_fields)]`): the kinds in snake_case, the fields `k` and `delta_ang`
 *   as written (never `deltaAng`; Rust refuses unknown fields). The shared shapes are
 *   `src-tauri/tests/fixtures/lineage/source_frames.json`, read by both suites.
 * - **The warning** (§4): every derived command returns the `Job` with its three source fields; an
 *   Unrecorded one (`source_note` set) is said at the click, "створено без джерела: <note>".
 */

import { invoke } from "@tauri-apps/api/core";

import type { Job, JobStatus } from "../types";

/**
 * Which frame of its source job an OptTS child was seeded from. Every index is 0-based, the index of
 * the array the panel took its seed from:
 * - `scan` — scan point `k` (point file `k+1`), 1D or 2D: the scan profile sends `tsIndex`, a 2D
 *   node `nodeRow − 1`;
 * - `neb_ts` — the NEB job's converged TS (`neb.ts_geometry`); `neb_image` — MEP image `k` (no v1
 *   caller);
 * - `mode` — the TS job's final geometry displaced along `.hess` column `k` by `delta_ang` Å
 *   (`+δ` forward, `−δ` backward: the Connectivity children);
 * - `final` — the job's final geometry (no v1 caller).
 */
export type SourceFrame =
  | { kind: "final" }
  | { kind: "scan"; k: number }
  | { kind: "neb_image"; k: number }
  | { kind: "neb_ts" }
  | { kind: "mode"; k: number; delta_ang: number };

export interface CreateOptTsJob {
  /** The job whose geometry seeded the child. */
  sourceJobId: string;
  /** The frame of that job the seed is. */
  sourceFrame: SourceFrame;
  title: string;
  inputContent: string;
}

/** `invoke`'s shape, injectable for tests. */
export type Invoke = <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;

/**
 * `create_optts_job`: creates the child, its stamp decided by Rust (Recorded when the input's
 * `* xyz` block is the claimed frame within 1e-6 Å; Unrecorded with the reason otherwise — the job is
 * still created, D4). The arguments are named one by one, so nothing but these four reaches Rust.
 */
export function createOptTsJob(a: CreateOptTsJob, call: Invoke = invoke): Promise<Job> {
  return call<Job>("create_optts_job", {
    sourceJobId: a.sourceJobId,
    sourceFrame: a.sourceFrame,
    title: a.title,
    inputContent: a.inputContent,
  });
}

/** The longest note the warning shows, in characters (the stored note is at most 500 bytes). */
export const UNRECORDED_NOTE_MAX_CHARS = 200;

/**
 * The one-line warning for a job created without a recorded source (§4), or null when the job is
 * Recorded or None. The note is put on one line and cut at {@link UNRECORDED_NOTE_MAX_CHARS}
 * characters (a cut note ends in `…`).
 */
export function unrecordedWarning(job: Pick<Job, "source_ref" | "source_note">): string | null {
  // `== null`: a row read from an older shape (or a partial test double) may lack the fields.
  if (job.source_ref != null || job.source_note == null) return null;
  return `створено без джерела: ${oneLineNote(job.source_note, UNRECORDED_NOTE_MAX_CHARS)}`;
}

/**
 * A stored `source_note` on one line (whitespace runs collapsed), cut at `maxChars` characters when
 * given (a cut note ends in `…`). Shared by the create-time warning and the card's lines.
 */
export function oneLineNote(note: string, maxChars?: number): string {
  const chars = Array.from(note.replace(/\s+/g, " ").trim());
  return maxChars !== undefined && chars.length > maxChars ? `${chars.slice(0, maxChars - 1).join("")}…` : chars.join("");
}

/** The warnings of several created children (a fan-out), each named by its title. */
export function unrecordedWarnings(jobs: Pick<Job, "title" | "source_ref" | "source_note">[]): string[] {
  const out: string[] = [];
  for (const job of jobs) {
    const w = unrecordedWarning(job);
    if (w !== null) out.push(`“${job.title}” ${w}`);
  }
  return out;
}

// ── The job card's two reads (ADR-031 §8, unit L4) ──────────────────────────────────────────────

/** Mirrors `lineage::chain::ChainElement`: one job in a source chain, with what it records of its own source. */
export interface ChainElement {
  id: string;
  title: string;
  status: JobStatus;
  /** The canonical ref of the frame this job was seeded from (the previous element's frame, or the
   *  chain's end); null for a None or Unrecorded job. */
  source_ref: string | null;
  /** The reason an Unrecorded job has no source; null otherwise. */
  source_note: string | null;
}

/** Mirrors `lineage::chain::ChainEnd` (`#[serde(tag = "kind", rename_all = "snake_case")]`): why the walk stopped. */
export type ChainEnd =
  /** The oldest element names no source (a None or an Unrecorded job). */
  | { kind: "root" }
  /** The oldest element's stored ref, with no job behind it: a deleted source, a molecule, a SMILES. */
  | { kind: "ref"; source_ref: string }
  /** The walk met `job_id` a second time (corrupt data); it stopped. */
  | { kind: "cycle"; job_id: string }
  /** 32 hops were followed and the oldest element has a further source job. */
  | { kind: "capped" };

/** Mirrors `lineage::chain::SourceChain`: the chain **newest last** (the last element is the job asked about). */
export interface SourceChain {
  elements: ChainElement[];
  end: ChainEnd;
}

/** Mirrors `lineage::chain::DerivedJob`: one job seeded from a given job. */
export interface DerivedJob {
  id: string;
  title: string;
  status: JobStatus;
  source_ref: string | null;
}

/** `get_source_chain`: the job's ancestry, read-only. Rejects with `NotFound` for an unknown id. */
export function getSourceChain(jobId: string, call: Invoke = invoke): Promise<SourceChain> {
  return call<SourceChain>("get_source_chain", { jobId });
}

/** `list_derived_jobs`: the jobs seeded from this one, oldest first, read-only. */
export function listDerivedJobs(jobId: string, call: Invoke = invoke): Promise<DerivedJob[]> {
  return call<DerivedJob[]>("list_derived_jobs", { jobId });
}
