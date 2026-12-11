import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { buildConnectivityChildren, connectivityFrames, imaginaryModeOf } from "./connectivity";
import { DEFAULT_CONNECTIVITY_DELTA_ANGSTROM } from "../spectrum/mode";
import type { ParsedResults } from "../types";

/**
 * The TypeScript half of the Connectivity lineage fixture (ADR-031 L3, the L1 carry LOW-4). The real
 * panel path — `imaginaryModeOf`, `buildConnectivityChildren`, `connectivityFrames` — runs on the
 * saddle TS as Rust stores it (`saddle_ts.json`, written and checked by the Rust suite from the
 * verified `.hess` reader), and its children are compared with the committed
 * `connectivity_children.json`. The Rust half (`lineage/writer_tests.rs`,
 * `the_typescript_connectivity_children_are_recorded`) creates each child through the real
 * `create_optts_job_conn` with its frame and requires it Recorded as `job:ts/mode:6:±δ`.
 *
 * A drift goes red on the side that moved: a change here no longer gives the committed file (this
 * test); a change in Rust no longer records it (the Rust test). Set `LINEAGE_FIXTURES_WRITE=1` to
 * rewrite the file after a deliberate change — and then the Rust test decides whether the new
 * children are still the frames they claim.
 *
 * **What the variable does to this test:** with it set, the build is written to the file before the
 * compare, so the byte-compare here is green by construction — it checks nothing. The honesty check
 * that remains is the Rust test, which still runs on whatever was written. So set it for one command
 * only (`LINEAGE_FIXTURES_WRITE=1 npx vitest run src/scene/connectivity.fixture.test.ts`), never export
 * it in a shell or CI, then run `cargo test` and review the file's diff. The Rust side's
 * `saddle_ts.json` check behaves the same way under the same variable.
 */

const DIR = resolve(process.cwd(), "src-tauri/tests/fixtures/lineage");

interface SaddleTs {
  ts_input: string;
  final_geometry: ParsedResults["final_geometry"];
  frequencies: Pick<NonNullable<ParsedResults["frequencies"]>, "frequencies_cm" | "imaginary_count" | "n_modes" | "normal_modes">;
}

/** The `%maxcore` the children are built with (any fitted value; Rust compares only the `* xyz` block). */
const MAXCORE_MIB = 2000;
const DELTAS = [DEFAULT_CONNECTIVITY_DELTA_ANGSTROM, 0.35];

function build(saddle: SaddleTs) {
  // The panel reads only these fields of `results.frequencies`; the rest are not in the fixture.
  const mode = imaginaryModeOf(saddle.frequencies as NonNullable<ParsedResults["frequencies"]>);
  if (mode === null) throw new Error("the saddle has exactly one imaginary mode");
  const children = DELTAS.flatMap((delta) => {
    const { forwardInput, backwardInput } = buildConnectivityChildren(saddle.ts_input, saddle.final_geometry, mode.vector, delta, MAXCORE_MIB);
    const frames = connectivityFrames(mode.imagIdx, delta);
    return [forwardInput, backwardInput].map((input_content, index) => ({
      delta_ang: delta,
      index,
      source_frame: frames[index],
      input_content,
    }));
  });
  return {
    _comment:
      "ADR-031 L3: the Connectivity children as the TypeScript builds them on saddle_ts.json (imaginaryModeOf, buildConnectivityChildren, connectivityFrames). Written and checked by src/scene/connectivity.fixture.test.ts (LINEAGE_FIXTURES_WRITE=1 rewrites it); each child is created and required Recorded by lineage/writer_tests.rs (the_typescript_connectivity_children_are_recorded).",
    imag_idx: mode.imagIdx,
    maxcore_mib: MAXCORE_MIB,
    children,
  };
}

describe("the Connectivity children as the TypeScript builds them (ADR-031 L3)", () => {
  const saddle = JSON.parse(readFileSync(resolve(DIR, "saddle_ts.json"), "utf8")) as SaddleTs;

  it("takes the saddle's one imaginary mode at .hess column 6", () => {
    expect(saddle.frequencies.imaginary_count).toBe(1);
    expect(imaginaryModeOf(saddle.frequencies as NonNullable<ParsedResults["frequencies"]>)?.imagIdx).toBe(6);
  });

  // CONTROL (`ctl:ts_mode_fixture`, TypeScript half): swap the signs in `connectivityFrames`, or the
  // phase of `displaceAlongImaginaryMode` → the build no longer gives the committed file → red.
  it("gives the committed connectivity_children.json", () => {
    const path = resolve(DIR, "connectivity_children.json");
    const built = `${JSON.stringify(build(saddle), null, 2)}\n`;
    if (process.env.LINEAGE_FIXTURES_WRITE === "1") writeFileSync(path, built);
    expect(readFileSync(path, "utf8"), "[ctl:ts_mode_fixture] rewrite with LINEAGE_FIXTURES_WRITE=1 if the change is deliberate").toBe(built);
  });
});
