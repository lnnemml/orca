import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { boltzmannWeights, deltaEKcal, parseEnsemble, ROOM_TEMPERATURE_K } from "./ensemble";

/**
 * The TypeScript half of the ensemble-weighting parity (ADR-027 W1-M amendment, item 5, F3). The Rust
 * port is `src-tauri/src/mcp/tools/goat.rs` (`delta_e_kcal`, `boltzmann_weights`), asserted by
 * `goat_tests.rs::the_weights_equal_the_typescript_functions`. Both sides hold to the same golden
 * file, written by these functions on a real 108-member GOAT ensemble — so the two implementations
 * stay equal, and a drift on either side goes red on that side.
 */

interface Golden {
  fixture: string;
  temperature_k: number;
  energy_eh: number[];
  delta_e_kcal_mol: number[];
  boltzmann_weight: number[];
}

const golden = JSON.parse(
  readFileSync(resolve(process.cwd(), "src-tauri/tests/fixtures/goat/boltzmann_parity.json"), "utf8"),
) as Golden;

function expectClose(actual: number[], expected: number[]) {
  expect(actual.length).toBe(expected.length);
  actual.forEach((x, k) => {
    expect(Math.abs(x - expected[k])).toBeLessThanOrEqual(1e-12 * Math.max(Math.abs(expected[k]), 1e-3));
  });
}

describe("ensemble weighting parity with the Rust port (ADR-027 W1-M, F3)", () => {
  const conformers = parseEnsemble(readFileSync(resolve(process.cwd(), golden.fixture), "utf8"));

  it("reads the same fixture to the same energies", () => {
    expect(conformers).not.toBeNull();
    expect(conformers!.map((c) => c.energy)).toEqual(golden.energy_eh);
    expect(golden.temperature_k).toBe(ROOM_TEMPERATURE_K);
  });

  it("gives the golden ΔE and weights", () => {
    expectClose(deltaEKcal(conformers!), golden.delta_e_kcal_mol);
    expectClose(boltzmannWeights(conformers!, golden.temperature_k), golden.boltzmann_weight);
  });
});
