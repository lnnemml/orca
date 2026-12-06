import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import type { SolvatorCluster } from "../types";
import { clusterHeader, clusterScene, clusterXyzText, inputHasSolvator } from "./solvatorCluster";

/** The TS half of the `%solvator` gate parity; the Rust half is
 * `results::tests::input_has_solvator_matches_the_shared_parity_table`. Both read this file. */
const cases = JSON.parse(
  readFileSync(resolve(process.cwd(), "src-tauri/tests/fixtures/input_has_solvator_cases.json"), "utf8"),
) as { input: string; expected: boolean; why: string }[];

/** A small synthetic cluster: a 2-atom "solute" + one 3-atom "solvent" (water). */
const CLUSTER: SolvatorCluster = {
  source: "property_txt",
  elements: ["K", "Cl", "O", "H", "H"],
  xyz_angstrom: [
    [0, 0, 0],
    [2.9, 0, 0],
    [-2.7, 0, 0],
    [-3.2, 0.75, 0],
    [-3.2, -0.75, 0],
  ],
  solute_atoms: 2,
  solvent_atoms: 3,
  solute_max_delta_angstrom: 1.8e-8,
};

describe("inputHasSolvator — parity with Rust's input_has_solvator", () => {
  it("has a table with both outcomes", () => {
    expect(cases.length).toBeGreaterThanOrEqual(10);
    expect(cases.some((c) => c.expected)).toBe(true);
    expect(cases.some((c) => !c.expected)).toBe(true);
  });
  it.each(cases.map((c) => [c.why, c] as const))("%s", (_why, c) => {
    expect(inputHasSolvator(c.input)).toBe(c.expected);
  });
});

describe("clusterScene", () => {
  it("splits solute and solvent into two fragments, in row order", () => {
    const s = clusterScene(CLUSTER);
    expect(s.fragments.map((f) => f.atoms.map((a) => a.element))).toEqual([["K", "Cl"], ["O", "H", "H"]]);
    expect(s.fragments[1].atoms[0]).toMatchObject({ x: -2.7, y: 0, z: 0 });
    expect(s.nextAtomId).toBe(5);
  });
  it("has no solvent fragment when nothing was added", () => {
    const s = clusterScene({ ...CLUSTER, elements: ["K", "Cl"], xyz_angstrom: CLUSTER.xyz_angstrom.slice(0, 2), solvent_atoms: 0 });
    expect(s.fragments).toHaveLength(1);
  });
});

describe("clusterHeader", () => {
  it("states counts, source and an unmoved solute", () => {
    const h = clusterHeader(CLUSTER);
    expect(h.counts).toBe("5 atoms — solute 2 + solvent 3 · from input.property.txt");
    expect(h.delta).toBe("solute max Δ 0.000 Å");
    expect(h.moved).toBe(false);
  });
  it("calls out a moved solute with 3 decimals", () => {
    const h = clusterHeader({ ...CLUSTER, source: "solvator_xyz", solute_max_delta_angstrom: 1.1289214 });
    expect(h.counts).toContain("from input.solvator.xyz");
    expect(h.delta).toBe("solute moved max Δ 1.129 Å");
    expect(h.moved).toBe(true);
  });
});

describe("clusterXyzText", () => {
  it("is xmol: count, a comment naming the job and the source, one row per atom", () => {
    const text = clusterXyzText(CLUSTER, "979d5669-3d57");
    const lines = text.split("\n");
    expect(lines[0]).toBe("5");
    expect(lines[1]).toBe("SOLVATOR cluster of job 979d5669-3d57 from input.property.txt (solute 2 + solvent 3 atoms)");
    expect(lines.slice(2, 7).map((l) => l.trim().split(/\s+/))).toEqual([
      ["K", "0.00000000", "0.00000000", "0.00000000"],
      ["Cl", "2.90000000", "0.00000000", "0.00000000"],
      ["O", "-2.70000000", "0.00000000", "0.00000000"],
      ["H", "-3.20000000", "0.75000000", "0.00000000"],
      ["H", "-3.20000000", "-0.75000000", "0.00000000"],
    ]);
    expect(text.endsWith("\n")).toBe(true);
    expect(lines).toHaveLength(8); // 2 header lines + 5 rows + the trailing newline
  });
});
