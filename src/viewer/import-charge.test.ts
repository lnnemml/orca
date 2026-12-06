import { describe, it, expect } from "vitest";
import { elementsOfAtomLines, validateChargeMultiplicity } from "./import-charge";

const water = ["O", "H", "H"]; // 10 e-
const ch3 = ["C", "H", "H", "H"]; // 9 e- neutral (radical)

describe("elementsOfAtomLines", () => {
  it("takes the first token of each coordinate line", () => {
    expect(elementsOfAtomLines(["O   0.0   0.0   0.1", " H 0 0 1"])).toEqual(["O", "H"]);
  });
});

describe("validateChargeMultiplicity", () => {
  it("accepts a neutral singlet water (10 e-)", () => {
    expect(validateChargeMultiplicity(water, 0, 1)).toEqual({ ok: true, electrons: 10 });
  });

  it("accepts a triplet water — arithmetic only, not a ground-state opinion", () => {
    expect(validateChargeMultiplicity(water, 0, 3)).toEqual({ ok: true, electrons: 10 });
  });

  it("counts electrons as Σ Z - charge (cation: odd count needs an even multiplicity)", () => {
    expect(validateChargeMultiplicity(water, 1, 2)).toEqual({ ok: true, electrons: 9 });
    const r = validateChargeMultiplicity(water, 1, 1);
    expect(r).toMatchObject({ ok: false, reason: "parity-mismatch", electrons: 9 });
  });

  it("the methyl radical needs a doublet, not a singlet", () => {
    expect(validateChargeMultiplicity(ch3, 0, 2).ok).toBe(true);
    expect(validateChargeMultiplicity(ch3, 0, 1)).toMatchObject({ ok: false, reason: "parity-mismatch" });
  });

  it("an anion flips the parity: CH3- (10 e-) is a singlet, a doublet is refused", () => {
    expect(validateChargeMultiplicity(ch3, -1, 1).ok).toBe(true);
    expect(validateChargeMultiplicity(ch3, -1, 2)).toMatchObject({ ok: false, reason: "parity-mismatch" });
  });

  it("the parity message says 'structure' and names the nearest valid value", () => {
    const r = validateChargeMultiplicity(water, 0, 2);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.message).toMatch(/^This structure has 10 electrons \(even\)/);
  });

  it("refuses a multiplicity above electrons + 1 even when its parity is right", () => {
    // H2: 2 e-, multiplicity 5 has the right parity (odd) but needs 4 unpaired electrons.
    expect(validateChargeMultiplicity(["H", "H"], 0, 5)).toMatchObject({
      ok: false,
      reason: "multiplicity-too-high",
    });
    expect(validateChargeMultiplicity(["H", "H"], 0, 3).ok).toBe(true);
  });

  it("refuses a charge that leaves a negative electron count", () => {
    expect(validateChargeMultiplicity(["H"], 3, 1)).toMatchObject({
      ok: false,
      reason: "negative-electron-count",
      electrons: -2,
    });
  });

  it("zero electrons (H+) is a valid singlet", () => {
    expect(validateChargeMultiplicity(["H"], 1, 1)).toEqual({ ok: true, electrons: 0 });
  });

  it("no silent default: NaN (an empty field) and fractions are refused by name", () => {
    expect(validateChargeMultiplicity(water, NaN, 1)).toMatchObject({ reason: "charge-not-integer" });
    expect(validateChargeMultiplicity(water, 0.5, 1)).toMatchObject({ reason: "charge-not-integer" });
    expect(validateChargeMultiplicity(water, 0, NaN)).toMatchObject({ reason: "multiplicity-not-positive-integer" });
    expect(validateChargeMultiplicity(water, 0, 0)).toMatchObject({ reason: "multiplicity-not-positive-integer" });
    expect(validateChargeMultiplicity(water, 0, 1.5)).toMatchObject({ reason: "multiplicity-not-positive-integer" });
  });

  it("names an empty structure and the unknown elements instead of guessing", () => {
    expect(validateChargeMultiplicity([], 0, 1)).toMatchObject({ ok: false, reason: "no-atoms" });
    const r = validateChargeMultiplicity(["O", "Xx", "C1", "Xx", "X"], 0, 1);
    expect(r).toMatchObject({ ok: false, reason: "unknown-element", unknownElements: ["Xx", "C1", "X"] });
    if (!r.ok) expect(r.message).toContain("Xx, C1, X");
  });

  it("an unknown element never masks a charge or multiplicity that is not a whole number", () => {
    expect(validateChargeMultiplicity(["O", "X"], 0.5, 1)).toMatchObject({ reason: "charge-not-integer" });
    expect(validateChargeMultiplicity(["O", "X"], 0, 0)).toMatchObject({ reason: "multiplicity-not-positive-integer" });
  });

  it("normalises element casing like the scene (CL, cl)", () => {
    expect(validateChargeMultiplicity(["CL", "h"], 0, 1)).toEqual({ ok: true, electrons: 18 });
  });
});
