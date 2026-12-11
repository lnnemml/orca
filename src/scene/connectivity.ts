/**
 * Connectivity check — the CREATE side (Phase 4.5 Stage E2).
 *
 * A located transition state's single imaginary mode IS the reaction coordinate.
 * Displacing the TS geometry ±δ along it and relaxing (plain Opt) lands in the two
 * minima the saddle connects — a poor-man's IRC that answers "does this TS join the
 * two basins I meant?". Validated on the real MeNH₂+EtI TS (forward → product N–C 1.51
 * / C–I 4.12; backward → reactant N–C 3.6 / C–I 2.2). See `wiki/orca/connectivity.md`.
 *
 * This module turns a TS geometry + its imaginary mode into the TWO plain-Opt child
 * inputs. It is PURE / React-free and REUSES, without a second implementation:
 *  - `displaceAlongImaginaryMode` (`spectrum/mode.ts`) — the ±δ displacement, itself
 *    the validated animation math; the imaginary-mode vector is passed in, never
 *    re-parsed here.
 *  - `buildReoptInput` (`scene/reopt.ts`) — the plain-Opt (`freq: false`) child
 *    builder, carrying THE CHARGE FOOTGUN discipline: (charge, mult) are inherited from
 *    the TS input's `* xyz` line and asserted back out of each emitted child.
 *
 * COMPARABILITY: the endpoints must relax on the SAME surface as the TS, so method +
 * solvation are inherited **verbatim** from the TS input (`methodSolvationKeywords`,
 * the shared `!`-line reader) and carried in `buildReoptInput`'s composite slot — never
 * defaulted to r2SCAN-3c / no-solvent. Only the job type changes (OptTS Freq → Opt).
 */

import { buildReoptInput } from "./reopt";
import { methodSolvationKeywords } from "../reactions/compare";
import { displaceAlongImaginaryMode, modeDisplacements, type Geometry } from "../spectrum/mode";
import type { Conformer } from "./ensemble";
import type { SourceFrame } from "../jobs/lineage";
import type { ParsedResults } from "../types";

/** A displaced endpoint as a single-conformer seed for `buildReoptInput`. Energy/index
 * are immaterial here (the child re-optimizes the geometry); only `atoms` is used. */
function geometryToConformer(g: Geometry): Conformer {
  return {
    atoms: g.elements.map((element, i) => ({
      element,
      x: g.xyz_angstrom[i][0],
      y: g.xyz_angstrom[i][1],
      z: g.xyz_angstrom[i][2],
    })),
    energy: Number.NaN,
    index: 0,
  };
}

export interface ConnectivityChildren {
  /** `! … Opt` input for the +δ endpoint (relaxes toward one basin). */
  forwardInput: string;
  /** `! … Opt` input for the −δ endpoint (relaxes toward the other basin). */
  backwardInput: string;
}

/**
 * Build the two plain-Opt child inputs for a connectivity check: displace `tsGeometry`
 * ±`deltaAngstrom` along `imaginaryMode` (flat 3N — from `modeDisplacements(...).flat()`,
 * NOT re-parsed) and emit each endpoint via {@link buildReoptInput} with `freq: false`.
 * Method + solvation are inherited from `tsInput` verbatim (comparability); charge is
 * inherited and asserted by `buildReoptInput`.
 *
 * `maxcoreMib` is REQUIRED (ADR-024 o27.3): both children get the value fitted for the chosen
 * run target, asserted by `buildReoptInput`.
 *
 * @throws (via the reused helpers) on a 3N/atom mismatch, a source with no inline
 * `* xyz` block (never defaults charge to 0), or an emitted child whose (charge, mult),
 * atom order or `%maxcore` does not match — a bad child never reaches the create boundary.
 */
export function buildConnectivityChildren(
  tsInput: string,
  tsGeometry: Geometry,
  imaginaryMode: number[],
  deltaAngstrom: number,
  maxcoreMib: number,
): ConnectivityChildren {
  const { forward, backward } = displaceAlongImaginaryMode(
    tsGeometry,
    imaginaryMode,
    deltaAngstrom,
  );
  // Method + solvation verbatim from the TS `!` line (job-type keywords stripped),
  // carried in the composite slot; `buildReoptInput` inherits/asserts charge itself.
  const method = methodSolvationKeywords(tsInput).join(" ");
  const build = (g: Geometry) =>
    buildReoptInput(tsInput, geometryToConformer(g), maxcoreMib, { method, freq: false });
  return { forwardInput: build(forward), backwardInput: build(backward) };
}

/**
 * The located TS's imaginary mode, as the Connectivity panel takes it: exactly one imaginary
 * frequency, `imagIdx = frequencies_cm.findIndex(v < 0)` — the `.hess` column (the translation and
 * rotation zeros included) — and its flat 3N vector (`modeDisplacements(...).flat()`, never
 * re-parsed). Null when there is not exactly one, or the matrix is refused.
 */
export function imaginaryModeOf(f: ParsedResults["frequencies"]): { imagIdx: number; vector: number[] } | null {
  if (!f || f.imaginary_count !== 1) return null;
  const imagIdx = f.frequencies_cm.findIndex((v) => v < 0);
  if (imagIdx < 0) return null;
  try {
    return { imagIdx, vector: modeDisplacements(f.normal_modes, f.n_modes, imagIdx).flat() };
  } catch {
    return null;
  }
}

/**
 * The frame each child claims (ADR-031 §4), in {@link buildConnectivityChildren}'s order: child 0
 * (`forwardInput`, `+δ`, phase ¼) is `{mode, k: imagIdx, delta_ang: +δ}`, child 1 (`backwardInput`,
 * `−δ`, phase ¾) is `{…, delta_ang: −δ}`. Rust recomputes each displacement from the TS job's own
 * `final_geometry` and `.hess` column `imagIdx` and records the child only when its input matches.
 */
export function connectivityFrames(imagIdx: number, deltaAngstrom: number): [SourceFrame, SourceFrame] {
  return [
    { kind: "mode", k: imagIdx, delta_ang: deltaAngstrom },
    { kind: "mode", k: imagIdx, delta_ang: -deltaAngstrom },
  ];
}
