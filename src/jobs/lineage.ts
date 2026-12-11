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

import type { Job } from "../types";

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
  const note = Array.from(job.source_note.replace(/\s+/g, " ").trim());
  const shown = note.length > UNRECORDED_NOTE_MAX_CHARS ? `${note.slice(0, UNRECORDED_NOTE_MAX_CHARS - 1).join("")}…` : note.join("");
  return `створено без джерела: ${shown}`;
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
