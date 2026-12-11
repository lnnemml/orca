/**
 * The three navigating refines' shared click (ADR-024 o27.4.3): the scan profile's maximum, the NEB
 * band's climbing image and a 2D-surface node each seed one OptTS child. The run target is read
 * **first**, at the click; then the source job's own input is read (never reconstructed), the child is
 * fitted for that target, built, created, moved to the picked group and opened with auto-run on the
 * **same** target — the detail submits it (`openAndRun`), as Create & Run does.
 *
 * The child's source (ADR-031 §4): each panel names the frame its seed came from (`sourceFrame`) next
 * to the seed, and the refine hands that frame to `create` with the built input, so Rust checks the
 * child's coordinates against that frame. An Unrecorded child is said on its detail, which the click
 * opens (`justCreated`).
 */

import { buildOptTSInput, type OptTSOptions, type TsGuessGeometry } from "../scene/optts";
import type { Job } from "../types";
import { fanoutReport, runFanout, type FanoutDeps, type FanoutTarget } from "./fanout";
import { unrecordedWarning, type SourceFrame } from "./lineage";

/**
 * Open a refine's new child with auto-run on `target` (o27.12.1). `createdNotice` is the child's
 * one-line warning when it was created without a recorded source (ADR-031 §4), shown on the detail
 * the click opens — the panel itself is gone by then; null or absent otherwise.
 */
export type OpenAndRun = (jobId: string, target: string | null, createdNotice?: string | null) => void;

export interface OptTsRefine {
  /** The select's choice now — called once, before anything is awaited. */
  readTarget: () => FanoutTarget;
  /** The source job: the scan / NEB job whose geometry seeds the child. */
  sourceJobId: string;
  /** The child's title. */
  title: string;
  seed: TsGuessGeometry;
  /** The frame of the source job `seed` is (ADR-031 §4) — passed to `create` unchanged. */
  sourceFrame: SourceFrame;
  /** The OptTS method override (`{}` = inherit, the byte-identical path). */
  options: OptTSOptions;
  /** `get_job`. */
  getJob: (id: string) => Promise<Job>;
  /** `createOptTsJob` for the built input and the seed's frame. */
  create: (input: string, sourceFrame: SourceFrame) => Promise<Job>;
  deps: Omit<FanoutDeps, "create">;
  /** Open the child's detail with auto-run on `target` (`onOpenAndRun`), with its Unrecorded warning. */
  openAndRun: OpenAndRun;
}

/**
 * Run one refine. Null when the child was opened; otherwise the message for the panel's banner —
 * "no job was created" only when that is true (o27.5).
 */
export async function runOptTsRefine(r: OptTsRefine): Promise<string | null> {
  const target = r.readTarget();
  let source: Job;
  try {
    source = await r.getJob(r.sourceJobId);
  } catch (e) {
    return `could not read the source job: ${String(e)} — no job was created`;
  }
  // The created child, so its open — or the report, when the run stops before the open — carries the
  // child's own warning (an Unrecorded source, ADR-031 §4).
  const made: { job: Job | null } = { job: null };
  const result = await runFanout(
    {
      readTarget: () => target,
      build: (mib) => [buildOptTSInput(source.input_content, r.seed, mib, r.options)],
      run: {
        kind: "open",
        openAndRun: (id, t) => r.openAndRun(id, t, made.job?.id === id ? unrecordedWarning(made.job) : null),
      },
    },
    {
      ...r.deps,
      create: async (input) => {
        made.job = await r.create(input, r.sourceFrame);
        return made.job;
      },
    },
  );
  if (result.kind === "created" && result.children.every((c) => c.kind === "opened")) return null;
  // The child exists but was not opened (its group or its open failed): the panel is still here, so
  // its banner says the child has no recorded source, as New Job's group-failure error does.
  const note = made.job === null ? null : unrecordedWarning(made.job);
  const report = fanoutReport(result);
  return note === null ? report : `${report} (“${made.job?.title ?? ""}” ${note})`;
}
