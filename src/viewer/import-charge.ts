/**
 * Charge / multiplicity validation for a structure imported from a file (W1-U, A12). Pure.
 *
 * An xyz file carries no charge or multiplicity, so the import step asks for them and this decides
 * whether the pair is possible for the atoms in the file. It reuses the scene's atomic-number
 * table (`atomicNumber`, H–Rn) and the one parity rule (`electronParityIssue`). Arithmetic only —
 * it says a pair is IMPOSSIBLE, never that it is the right ground state (that is the chemist's call).
 */

import { electronParityIssue } from "../scene/parity";
import { atomicNumber } from "../scene/scene";

/** Why a (charge, multiplicity) pair is refused — a stable name per reason, for the UI and tests. */
export type ChargeMultiplicityReason =
  | "no-atoms"
  | "unknown-element"
  | "charge-not-integer"
  | "multiplicity-not-positive-integer"
  | "negative-electron-count"
  | "parity-mismatch"
  | "multiplicity-too-high";

export type ChargeMultiplicityResult =
  | { ok: true; electrons: number }
  | {
      ok: false;
      reason: ChargeMultiplicityReason;
      message: string;
      /** Set once the electron count is known (every reason after the element check). */
      electrons?: number;
      /** `unknown-element` only: the distinct symbols the Z table (H–Rn) does not know, in file order. */
      unknownElements?: string[];
    };

/** The element symbols of ORCA coordinate lines (`element x y z`) — the first token of each. */
export function elementsOfAtomLines(atomLines: readonly string[]): string[] {
  return atomLines.map((line) => line.trim().split(/\s+/)[0] ?? "");
}

/**
 * Is `charge` / `multiplicity` a possible pair for these atoms? Electrons = Σ Z − charge; the
 * multiplicity must be a positive integer of the parity the electron count allows (odd electrons ⇒
 * even multiplicity) and at most electrons + 1 (all spins parallel). The first failing check
 * names the reason; nothing is defaulted — a NaN from an empty field is `charge-not-integer`.
 */
export function validateChargeMultiplicity(
  elements: readonly string[],
  charge: number,
  multiplicity: number,
): ChargeMultiplicityResult {
  if (elements.length === 0) {
    return { ok: false, reason: "no-atoms", message: "The structure has no atoms." };
  }
  // The two input checks come BEFORE the element table: an unrecognised element must never mask a
  // charge or multiplicity that is not a whole number (the form lets the user confirm past
  // `unknown-element`, never past these).
  if (!Number.isInteger(charge)) {
    return { ok: false, reason: "charge-not-integer", message: "Charge must be a whole number." };
  }
  if (!Number.isInteger(multiplicity) || multiplicity < 1) {
    return {
      ok: false,
      reason: "multiplicity-not-positive-integer",
      message: "Multiplicity must be a whole number, 1 or more.",
    };
  }
  let protons = 0;
  const unknownElements: string[] = [];
  for (const el of elements) {
    try {
      protons += atomicNumber(el);
    } catch {
      if (!unknownElements.includes(el)) unknownElements.push(el);
    }
  }
  if (unknownElements.length > 0) {
    return {
      ok: false,
      reason: "unknown-element",
      unknownElements,
      message:
        `Electron count unknown (unrecognised element(s): ${unknownElements.join(", ")}) — ` +
        "the parity of charge and multiplicity is not checked.",
    };
  }
  const electrons = protons - charge;
  if (electrons < 0) {
    return {
      ok: false,
      reason: "negative-electron-count",
      electrons,
      message: `Charge ${charge} would leave ${electrons} electrons (Σ Z = ${protons}).`,
    };
  }
  const parity = electronParityIssue(electrons, multiplicity, "structure");
  if (parity !== null) {
    return { ok: false, reason: "parity-mismatch", electrons, message: parity.message };
  }
  if (multiplicity > electrons + 1) {
    return {
      ok: false,
      reason: "multiplicity-too-high",
      electrons,
      message: `Multiplicity ${multiplicity} needs ${multiplicity - 1} unpaired electrons; the structure has ${electrons}.`,
    };
  }
  return { ok: true, electrons };
}
