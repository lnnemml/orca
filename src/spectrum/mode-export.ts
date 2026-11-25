//! Normal-mode frame export — pure, node-tested, React-free (Part A of the "export the
//! geometry of a normal-mode frame" unit; wired to the buttons in `ModeAnimator`).
//!
//! **What you see is what you save.** The coordinates come from the SAME
//! `modeFrameXyz` / `modeFrameCoords` path the viewer is fed (one code path, no second
//! implementation of the scaling), in Å, in the `.hess $atoms` element order the caller
//! hands in. A displaced-TS geometry that is silently off (wrong sign, wrong scale,
//! reordered atoms) is a believable, wrong start for the next calculation — so the
//! exporter re-derives what matters from the text it is about to return (rule #9):
//!
//!  * atom count and element order are the input's;
//!  * the max atomic displacement vs the equilibrium, recomputed from the WRITTEN
//!    coordinates, equals the displacement the comment line states (≤ 1e-6 Å);
//!  * the displacement points the stated way (sign of Σ Δx·v equals the stated sign);
//!  * every atom sits at `eq + (stated/vmax)·v` (catches mode vectors permuted between atoms).
//!
//! The stated displacement `A·sin(2πφ)` is computed here independently of
//! `modeFrameCoords`, which is what lets the check bite when the scaling is broken.

import { classifyModes } from "./ir";
import { maxAtomicNorm, modeFrameXyz } from "./mode";

type Vec3 = [number, number, number];

/** Phase at which the busiest atom sits at +A (sin 2πφ = +1). */
export const MODE_PLUS_A_PHASE = 0.25;
/** Phase at which the busiest atom sits at −A (sin 2πφ = −1). */
export const MODE_MINUS_A_PHASE = 0.75;

/** Post-condition tolerance on the recomputed vs stated max displacement, Å. The xyz
 * rows carry 6 decimals (≤ 5e-7 per component → ≤ 8.7e-7 on a norm), so 1e-6 passes
 * honest rounding and fails any real scaling error. */
export const MODE_EXPORT_TOLERANCE_ANGSTROM = 1e-6;

export type ModeExportKind = "frame" | "plusA" | "minusA";

/**
 * The `what` part for `exportName(jobTitle, what, "xyz")`: `mode-<label>-frame`,
 * `mode-<label>-plusA`, `mode-<label>-minusA`.
 */
export function modeExportStem(modeLabel: string, kind: ModeExportKind): string {
  return `mode-${modeLabel}-${kind}`;
}

/**
 * The label the user sees for a mode — the SAME number the frequency table's `#`
 * column shows. That `#` is NOT `modeIndex + 1`: the table lists only the real
 * vibrations (`classifyModes(...).active`, `cm > 0`) numbered 1…N down the columns
 * (`IrSpectrumPanel.tsx` `FrequencyTable`, `ordinal`), so the exact-zero
 * translation/rotation modes and the imaginary modes are skipped. So:
 *  * a real mode → its 1-based position in `active` (the table's `#`), e.g. `"7"`;
 *  * an imaginary mode has NO `#` in the table (it is a button above it) → `"i<k>"`,
 *    k its 1-based position among the imaginary buttons, e.g. `"i1"`;
 *  * a zero mode is never shown or animated → throws (never a made-up label).
 */
export function modeTableLabel(modeIndex: number, frequenciesCm: number[]): string {
  if (modeIndex < 0 || modeIndex >= frequenciesCm.length) {
    throw new Error(`mode index ${modeIndex} out of range [0, ${frequenciesCm.length})`);
  }
  // The IR intensities do not enter the numbering, so none are passed.
  const { active, imaginary } = classifyModes(frequenciesCm, []);
  const a = active.findIndex((m) => m.index === modeIndex);
  if (a >= 0) return String(a + 1);
  const i = imaginary.findIndex((m) => m.index === modeIndex);
  if (i >= 0) return `i${i + 1}`;
  throw new Error(`mode ${modeIndex} is an exact-zero (translation/rotation) mode — not exportable`);
}

/**
 * {@link modeTableLabel}, but never throws — for use while RENDERING (there is no
 * ErrorBoundary, so a throw would blank the whole results card). If the table has no
 * number for the mode (a zero mode, an out-of-range index), the fallback is
 * `col<modeIndex>`: the raw `.hess` column, unambiguous and traceable, and visibly NOT
 * a table `#` (so it can never be mistaken for one). Exports stay enabled.
 */
export function modeLabelOrColumn(modeIndex: number, frequenciesCm: number[]): string {
  try {
    return modeTableLabel(modeIndex, frequenciesCm);
  } catch {
    return `col${modeIndex}`;
  }
}

export interface ModeFrameExportInput {
  /** `.hess $atoms` element order — the order `disp` rows belong to. */
  elements: string[];
  /** Equilibrium geometry, Å, index-aligned with `elements`. */
  equilibrium: Vec3[];
  /** The mode's per-atom vectors (`modeDisplacements`), as-is. */
  disp: Vec3[];
  /** Max atomic displacement A, Å (what the viewer's slider holds). */
  amplitudeAngstrom: number;
  /** Phase φ (the viewer's `phaseStep / PHASE_FRAMES`). */
  phase: number;
  /** The label from {@link modeTableLabel}. */
  modeLabel: string;
  /** Signed wavenumber, cm⁻¹ (negative ⇒ imaginary). */
  frequencyCm: number;
  jobTitle: string;
}

/** `+0.180` / `-0.180`; a value that rounds to zero is `+0.000` (never `-0.000`). */
function signed3(x: number): string {
  const s = x.toFixed(3);
  return Number(s) === 0 ? "+0.000" : x > 0 ? `+${s}` : s;
}

/** The comment line (single line; newlines in the title flattened like
 * `finalGeometryXyz`). `displacement` is the SIGNED max atomic displacement. */
function commentLine(inp: ModeFrameExportInput, signedDisplacement: number): string {
  const title = inp.jobTitle.replace(/\r?\n/g, " ").trim();
  const imag = inp.frequencyCm < 0 ? " (imaginary)" : "";
  const parts = [
    ...(title ? [title] : []),
    `mode ${inp.modeLabel}`,
    `ν ${inp.frequencyCm.toFixed(1)} cm⁻¹${imag}`,
    `displacement ${signed3(signedDisplacement)} Å (max atomic)`,
    `phase ${inp.phase.toFixed(4)}`,
  ];
  return parts.join(" · ");
}

/**
 * The post-condition (rule #9), on the TEXT about to be written. Throws on any
 * violation; returns nothing. `statedDisplacementAngstrom` is the signed number the
 * comment line states.
 *
 *  1. line 1 is the atom count N, line 2 exists, N body rows follow;
 *  2. the body's element symbols equal `elements`, in order;
 *  3. max_a |written_a − eq_a| equals |stated| within {@link MODE_EXPORT_TOLERANCE_ANGSTROM};
 *  4. Σ (written − eq)·v has the sign of `stated` (catches a sign flip, which 3 cannot);
 *  5. every atom's written position is eq + (stated/vmax)·v within the tolerance per
 *     component (catches two same-element atoms swapped, which 2 and 3 cannot).
 */
export function verifyModeFrameXyz(
  xyz: string,
  elements: string[],
  equilibrium: Vec3[],
  disp: Vec3[],
  statedDisplacementAngstrom: number,
): void {
  const n = elements.length;
  const lines = xyz.replace(/\n$/, "").split("\n");
  if (Number(lines[0]) !== n) {
    throw new Error(`mode export: atom-count line is "${lines[0]}", expected ${n}`);
  }
  const body = lines.slice(2);
  if (lines.length < 2 || body.length !== n) {
    throw new Error(`mode export: ${body.length} atom rows, expected ${n}`);
  }
  const perAtomScale = maxAtomicNorm(disp) > 0 ? statedDisplacementAngstrom / maxAtomicNorm(disp) : 0;
  let maxNorm = 0;
  let along = 0;
  let worstAtom = -1;
  let worstOff = 0;
  for (let a = 0; a < n; a++) {
    const [el, xs, ys, zs] = body[a].trim().split(/\s+/);
    if (el !== elements[a]) {
      throw new Error(`mode export: atom ${a} is ${el}, expected ${elements[a]} (element order changed)`);
    }
    const w: Vec3 = [Number(xs), Number(ys), Number(zs)];
    if (!w.every(Number.isFinite)) throw new Error(`mode export: atom ${a} has a non-numeric coordinate`);
    const d: Vec3 = [w[0] - equilibrium[a][0], w[1] - equilibrium[a][1], w[2] - equilibrium[a][2]];
    maxNorm = Math.max(maxNorm, Math.hypot(d[0], d[1], d[2]));
    along += d[0] * disp[a][0] + d[1] * disp[a][1] + d[2] * disp[a][2];
    const off = Math.max(
      Math.abs(d[0] - perAtomScale * disp[a][0]),
      Math.abs(d[1] - perAtomScale * disp[a][1]),
      Math.abs(d[2] - perAtomScale * disp[a][2]),
    );
    if (off > worstOff) {
      worstOff = off;
      worstAtom = a;
    }
  }
  if (Math.abs(maxNorm - Math.abs(statedDisplacementAngstrom)) > MODE_EXPORT_TOLERANCE_ANGSTROM) {
    throw new Error(
      `mode export: written max atomic displacement ${maxNorm.toFixed(6)} Å ≠ stated ` +
        `${Math.abs(statedDisplacementAngstrom).toFixed(6)} Å`,
    );
  }
  if (
    Math.abs(statedDisplacementAngstrom) > MODE_EXPORT_TOLERANCE_ANGSTROM &&
    Math.sign(along) !== Math.sign(statedDisplacementAngstrom)
  ) {
    throw new Error(
      `mode export: displacement direction contradicts the stated sign ` +
        `(${signed3(statedDisplacementAngstrom)} Å)`,
    );
  }
  if (worstOff > MODE_EXPORT_TOLERANCE_ANGSTROM) {
    throw new Error(
      `mode export: atom ${worstAtom} (${elements[worstAtom]}) is ${worstOff.toFixed(6)} Å away ` +
        `from eq + (stated/vmax)·v — rows reordered or mis-scaled`,
    );
  }
}

/**
 * The `.xyz` text of one normal-mode frame: `N\n<comment>\n<El x y z …>\n`. Coordinates
 * are `modeFrameXyz`'s (6 dp, Å, the caller's element order) — byte-for-byte the frame
 * the viewer shows at (amplitude, phase). Throws on a rigid mode (no motion to state),
 * non-finite inputs, or a failed post-condition ({@link verifyModeFrameXyz}).
 */
export function modeFrameExportXyz(inp: ModeFrameExportInput): string {
  const { elements, equilibrium, disp, amplitudeAngstrom, phase, frequencyCm } = inp;
  if (![amplitudeAngstrom, phase, frequencyCm].every(Number.isFinite)) {
    throw new Error("mode export: amplitude, phase and frequency must be finite");
  }
  if (!disp.some((v) => v[0] !== 0 || v[1] !== 0 || v[2] !== 0)) {
    throw new Error("mode export: the mode vector is all zeros (rigid mode) — nothing to export");
  }
  // The busiest atom's signed displacement, derived independently of modeFrameCoords.
  const signedDisplacement = amplitudeAngstrom * Math.sin(2 * Math.PI * phase);
  const shown = modeFrameXyz(elements, equilibrium, disp, amplitudeAngstrom, phase).split("\n");
  shown[1] = commentLine(inp, signedDisplacement); // replaces frameToXyz's "frame" placeholder
  const text = shown.join("\n") + "\n";
  verifyModeFrameXyz(text, elements, equilibrium, disp, signedDisplacement);
  return text;
}

/** The turning points: the busiest atom at +A (phase 1/4) or −A (phase 3/4). */
export function modeTurningPointXyz(
  inp: Omit<ModeFrameExportInput, "phase">,
  which: "plusA" | "minusA",
): string {
  return modeFrameExportXyz({
    ...inp,
    phase: which === "plusA" ? MODE_PLUS_A_PHASE : MODE_MINUS_A_PHASE,
  });
}
