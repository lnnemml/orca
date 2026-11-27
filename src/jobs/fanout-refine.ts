/**
 * The three navigating refines' shared click (ADR-024 o27.4.3): the scan profile's maximum, the NEB
 * band's climbing image and a 2D-surface node each seed one OptTS child. The run target is read
 * **first**, at the click; then the source job's own input is read (never reconstructed), the child is
 * fitted for that target, built, created, moved to the picked group and opened with auto-run on the
 * **same** target — the detail submits it (`openAndRun`), as Create & Run does.
 */

import { buildOptTSInput, type OptTSOptions, type TsGuessGeometry } from "../scene/optts";
import type { Job } from "../types";
import { fanoutReport, runFanout, type FanoutDeps, type FanoutTarget } from "./fanout";

export interface OptTsRefine {
  /** The select's choice now — called once, before anything is awaited. */
  readTarget: () => FanoutTarget;
  /** The source job: the scan / NEB job whose geometry seeds the child. */
  sourceJobId: string;
  /** The child's title. */
  title: string;
  seed: TsGuessGeometry;
  /** The OptTS method override (`{}` = inherit, the byte-identical path). */
  options: OptTSOptions;
  /** `get_job`. */
  getJob: (id: string) => Promise<Job>;
  /** `create_optts_job` for the built input. */
  create: (input: string) => Promise<Job>;
  deps: Omit<FanoutDeps, "create">;
  /** Open the child's detail with auto-run on `target` (`onOpenAndRun`). */
  openAndRun: (id: string, target: string | null) => void;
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
  const result = await runFanout(
    {
      readTarget: () => target,
      build: (mib) => [buildOptTSInput(source.input_content, r.seed, mib, r.options)],
      run: { kind: "open", openAndRun: r.openAndRun },
    },
    { ...r.deps, create: (input) => r.create(input) },
  );
  if (result.kind === "created" && result.children.every((c) => c.kind === "opened")) return null;
  return fanoutReport(result);
}
