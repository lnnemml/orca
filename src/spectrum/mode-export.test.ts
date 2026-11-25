import { describe, it, expect } from "vitest";

import { modeDisplacements, modeFrameXyz, maxAtomicNorm, modeFrameCoords } from "./mode";
import { classifyModes } from "./ir";
import {
  modeFrameExportXyz,
  modeTurningPointXyz,
  modeTableLabel,
  modeLabelOrColumn,
  modeExportStem,
  verifyModeFrameXyz,
  MODE_PLUS_A_PHASE,
  MODE_MINUS_A_PHASE,
  type ModeFrameExportInput,
} from "./mode-export";
import dex from "./__fixtures__/dexketoprofen-modes.json";

type Vec3 = [number, number, number];
const eq = dex.equilibrium_angstrom as Vec3[];
const K = dex.frequencies_cm.findIndex((f) => Math.abs(f - 1752.7) < 0.5); // C=O stretch
const disp = modeDisplacements(dex.normal_modes, dex.n_modes, K);
const A = 0.18;

function input(over: Partial<ModeFrameExportInput> = {}): ModeFrameExportInput {
  return {
    elements: dex.elements,
    equilibrium: eq,
    disp,
    amplitudeAngstrom: A,
    phase: 7 / 40,
    modeLabel: modeTableLabel(K, dex.frequencies_cm),
    frequencyCm: dex.frequencies_cm[K],
    jobTitle: "dexketoprofen freq",
    ...over,
  };
}

const rows = (xyz: string) => xyz.replace(/\n$/, "").split("\n").slice(2);

describe("modeFrameExportXyz — what you see is what you save", () => {
  it("rows equal modeFrameXyz at an arbitrary phase, row for row", () => {
    const shown = modeFrameXyz(dex.elements, eq, disp, A, 7 / 40).split("\n");
    const out = modeFrameExportXyz(input()).replace(/\n$/, "").split("\n");
    expect(out[0]).toBe(String(dex.elements.length));
    expect(out.slice(2)).toEqual(shown.slice(2));
  });

  it("±A turning points equal equilibrium ± A·v/vmax (busiest atom moves exactly A)", () => {
    const vmax = maxAtomicNorm(disp);
    for (const [which, sign] of [["plusA", 1], ["minusA", -1]] as const) {
      const out = rows(modeTurningPointXyz(input(), which));
      out.forEach((line, a) => {
        const [el, x, y, z] = line.split(" ");
        expect(el).toBe(dex.elements[a]);
        [x, y, z].forEach((v, c) =>
          expect(Number(v)).toBeCloseTo(eq[a][c] + (sign * A * disp[a][c]) / vmax, 6),
        );
      });
    }
    expect(MODE_PLUS_A_PHASE).toBe(0.25);
    expect(MODE_MINUS_A_PHASE).toBe(0.75);
  });

  it("comment line: title · mode # · ν 1 dp · signed displacement 3 dp · phase 4 dp", () => {
    const plus = modeTurningPointXyz(input(), "plusA").split("\n")[1];
    const minus = modeTurningPointXyz(input(), "minusA").split("\n")[1];
    const label = modeTableLabel(K, dex.frequencies_cm);
    expect(plus).toBe(
      `dexketoprofen freq · mode ${label} · ν 1752.7 cm⁻¹ · displacement +0.180 Å (max atomic) · phase 0.2500`,
    );
    expect(minus).toBe(
      `dexketoprofen freq · mode ${label} · ν 1752.7 cm⁻¹ · displacement -0.180 Å (max atomic) · phase 0.7500`,
    );
  });

  it("imaginary tag, and a zero-rounding displacement is +0.000 (never -0.000)", () => {
    const c = modeFrameExportXyz(input({ frequencyCm: -423.14, modeLabel: "i1", phase: 0 })).split("\n")[1];
    expect(c).toContain("ν -423.1 cm⁻¹ (imaginary)");
    expect(c).toContain("displacement +0.000 Å");
    const real = modeFrameExportXyz(input({ phase: 0.5 })).split("\n")[1];
    expect(real).not.toContain("(imaginary)");
    expect(real).toContain("displacement +0.000 Å");
  });

  it("atom count and element order are the input's", () => {
    const out = modeFrameExportXyz(input());
    expect(rows(out).map((l) => l.split(" ")[0])).toEqual(dex.elements);
    expect(rows(out)).toHaveLength(dex.elements.length);
    expect(out.endsWith("\n")).toBe(true);
  });

  it("a title with a newline is flattened to a single comment line", () => {
    const out = modeFrameExportXyz(input({ jobTitle: "job\r\nwith\nbreaks" }));
    expect(out.split("\n")[1]).toMatch(/^job with breaks · mode /);
    expect(rows(out)).toHaveLength(dex.elements.length); // body not shifted
  });

  it("refuses a rigid (all-zero) mode and non-finite input", () => {
    const zero = disp.map(() => [0, 0, 0] as Vec3);
    expect(() => modeFrameExportXyz(input({ disp: zero }))).toThrow(/rigid/);
    expect(() => modeFrameExportXyz(input({ phase: NaN }))).toThrow(/finite/);
  });

  it("the stem names", () => {
    expect(modeExportStem("7", "frame")).toBe("mode-7-frame");
    expect(modeExportStem("7", "plusA")).toBe("mode-7-plusA");
    expect(modeExportStem("i1", "minusA")).toBe("mode-i1-minusA");
  });
});

describe("modeTableLabel — the number the frequency table's # column shows", () => {
  it("is the 1-based ordinal among real modes, NOT modeIndex+1 (zero modes skipped)", () => {
    const { active } = classifyModes(dex.frequencies_cm, []);
    expect(active[0].index).toBe(6); // 6 zero modes precede the first real one
    expect(modeTableLabel(6, dex.frequencies_cm)).toBe("1");
    expect(modeTableLabel(K, dex.frequencies_cm)).toBe(String(active.findIndex((m) => m.index === K) + 1));
    expect(modeTableLabel(K, dex.frequencies_cm)).not.toBe(String(K + 1));
  });

  it("imaginary modes have no # → i<k> by button order; zero modes throw", () => {
    const f = [0, 0, -500, 100, -50, 200];
    expect(modeTableLabel(2, f)).toBe("i1");
    expect(modeTableLabel(4, f)).toBe("i2");
    expect(modeTableLabel(3, f)).toBe("1"); // imaginary do not shift the real numbering
    expect(modeTableLabel(5, f)).toBe("2");
    expect(() => modeTableLabel(0, f)).toThrow(/exact-zero/);
    expect(() => modeTableLabel(9, f)).toThrow(/out of range/);
  });
});

describe("modeLabelOrColumn — never throws while rendering", () => {
  it("equals modeTableLabel where that has an answer; col<index> where it would throw", () => {
    const f = [0, 0, -500, 100];
    expect(modeLabelOrColumn(3, f)).toBe(modeTableLabel(3, f));
    expect(modeLabelOrColumn(2, f)).toBe("i1");
    expect(modeLabelOrColumn(0, f)).toBe("col0"); // zero mode
    expect(modeLabelOrColumn(9, f)).toBe("col9"); // out of range
  });
});

describe("verifyModeFrameXyz — the post-condition bites (permanent negative controls)", () => {
  const stated = A * Math.sin(2 * Math.PI * 0.25);
  const good = modeFrameXyz(dex.elements, eq, disp, A, 0.25) + "\n";
  const check = (xyz: string, s = stated) => verifyModeFrameXyz(xyz, dex.elements, eq, disp, s);

  it("passes on the honest frame", () => {
    expect(() => check(good)).not.toThrow();
  });

  it("wrong scale (no ÷vmax) → stated ≠ written displacement", () => {
    const vmax = maxAtomicNorm(disp);
    const wrong = modeFrameCoords(eq, disp, A, 0.25).map((p, a) =>
      p.map((v, c) => eq[a][c] + (v - eq[a][c]) * vmax) as Vec3,
    );
    const lines = good.split("\n");
    const bad = [lines[0], lines[1], ...wrong.map((p, a) => `${dex.elements[a]} ${p.map((v) => v.toFixed(6)).join(" ")}`)].join("\n");
    expect(() => check(bad)).toThrow(/≠ stated/);
  });

  it("Bohr-for-Å (×1.889) → caught", () => {
    const bad = modeFrameXyz(dex.elements, eq, disp, A * 1.8897, 0.25);
    expect(() => check(bad)).toThrow(/≠ stated/);
  });

  it("sign flip (−A written where +A is stated) → caught by the direction check", () => {
    const bad = modeFrameXyz(dex.elements, eq, disp, A, 0.75);
    expect(() => check(bad)).toThrow(/direction contradicts/);
  });

  it("swapped atoms → element order caught", () => {
    const iH = dex.elements.findIndex((e) => e === "H");
    const swapped = good.replace(/\n$/, "").split("\n");
    [swapped[2], swapped[2 + iH]] = [swapped[2 + iH], swapped[2]];
    expect(() => check(swapped.join("\n"))).toThrow(/element order changed/);
  });

  it("mode vectors of two atoms swapped (max norm, count, order all intact) → per-atom check", () => {
    // The realistic permutation bug: displacements attached to the wrong atoms.
    const busiest = disp.reduce((best, v, i) => (Math.hypot(...v) > Math.hypot(...disp[best]) ? i : best), 0);
    const other = disp.findIndex((v, i) => i !== busiest && Math.hypot(...v) > 1e-3);
    const permuted = disp.map((v, i) => (i === busiest ? disp[other] : i === other ? disp[busiest] : v));
    const bad = modeFrameXyz(dex.elements, eq, permuted, A, 0.25) + "\n";
    expect(() => check(bad)).toThrow(/rows reordered or mis-scaled/);
  });

  it("dropped atom → count caught", () => {
    const lines = good.replace(/\n$/, "").split("\n");
    lines.splice(4, 1);
    expect(() => check(lines.join("\n"))).toThrow(/atom rows|atom-count/);
  });
});
