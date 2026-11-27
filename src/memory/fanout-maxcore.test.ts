import { afterEach, describe, expect, it } from "vitest";

import { buildReoptInput } from "../scene/reopt";
import { buildOptTSInput } from "../scene/optts";
import { buildConnectivityChildren } from "../scene/connectivity";
import { buildClusterReoptInput } from "../crest/reopt";
import { DEFAULT_BUILDER_STATE } from "../input-builder/build-input";
import { FALLBACK_LOCAL_MAXCORE_MIB, localMaxcore, reloadLocalMaxcore, setLocalMaxcore } from "./local-maxcore";
import { assertFanoutMaxcore, requireMaxcoreArgument } from "./fanout-maxcore";
import type { LocalFittedMaxcore } from "../types";

// ADR-024 o27.3 (rewrites the o26.13.4 gate): every fan-out builder takes its %maxcore as a REQUIRED
// argument — the value `fitted_maxcore(target)` fitted for the chosen run target — never the local
// accessor and never DEFAULT_BUILDER_STATE. 2300 is uni's P at 24 CPUs (wiki/orca/memory.md); the
// accessor is set to a different value so a builder reading it instead of its argument shows.
const FITTED = 2300;
const ACCESSOR = 1600;

const SOURCE = "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 0\nC 0 0 1.8\n*\n";
const SEED = { elements: ["N", "C"], xyz_angstrom: [[0, 0, 0], [0, 0, 2.353]] as [number, number, number][] };
const CONFORMER = {
  atoms: [
    { element: "N", x: 0, y: 0, z: 0 },
    { element: "C", x: 0, y: 0, z: 1.8 },
  ],
  energy: -1,
  index: 0,
};
const TS_INPUT = "! r2SCAN-3c OptTS Freq\n* xyz 0 1\nN 0 0 0\nC 2 0 0\n*\n";
const TS_GEOMETRY = { elements: ["N", "C"], xyz_angstrom: [[0, 0, 0], [2, 0, 0]] as [number, number, number][] };
const METHOD_STATE = {
  methodFamily: "dft" as const,
  composite: DEFAULT_BUILDER_STATE.composite,
  functional: "B3LYP",
  basis: "def2-SVP",
  dispersion: DEFAULT_BUILDER_STATE.dispersion,
  ri: DEFAULT_BUILDER_STATE.ri,
  xtbMethod: DEFAULT_BUILDER_STATE.xtbMethod,
  wavefunction: DEFAULT_BUILDER_STATE.wavefunction,
};

const maxcoreLines = (input: string) => input.split("\n").filter((l) => l.startsWith("%maxcore"));

/** Every fan-out builder, built with `mib`. */
function fanoutInputs(mib: number): Record<string, string> {
  const connectivity = buildConnectivityChildren(TS_INPUT, TS_GEOMETRY, [0, 0, 0, 1, 0, 0], 0.1, mib);
  return {
    "scene/reopt (conformer re-opt)": buildReoptInput(SOURCE, CONFORMER, mib),
    "scene/optts (inherit: scan/NEB/2D refines)": buildOptTSInput(SOURCE, SEED, mib),
    "scene/optts (methodState override)": buildOptTSInput(SOURCE, SEED, mib, { methodState: METHOD_STATE }),
    "scene/connectivity forward": connectivity.forwardInput,
    "scene/connectivity backward": connectivity.backwardInput,
  };
}

afterEach(() => setLocalMaxcore(null));

describe("the local accessor (o26.13.4): only CREST's buffer and the New Job form read it now", () => {
  it("is 2000 before it loads, the loaded value after, and keeps its value on a failed load", async () => {
    expect(localMaxcore()).toBe(FALLBACK_LOCAL_MAXCORE_MIB);
    expect(FALLBACK_LOCAL_MAXCORE_MIB).toBe(DEFAULT_BUILDER_STATE.maxcore);
    const reply: LocalFittedMaxcore = {
      ranks: 8,
      mem_total_kib: { state: "known", value: 15988408 },
      proposal_mib: 1600,
      default_maxcore_mib: 1600,
    };
    await reloadLocalMaxcore(async () => reply);
    expect(localMaxcore()).toBe(1600);
    await reloadLocalMaxcore(async () => {
      throw new Error("ipc down");
    });
    expect(localMaxcore()).toBe(1600);
  });

  it("the CREST cluster buffer (not a fan-out, o27.1) still takes the accessor's value", () => {
    setLocalMaxcore(ACCESSOR);
    expect(maxcoreLines(buildClusterReoptInput(SEED, 0, 1, { solvent: "water" }))).toEqual([`%maxcore ${ACCESSOR}`]);
  });
});

describe("the fan-out builders take %maxcore as a required argument (o27.3)", () => {
  // CONTROL: any one builder reading `localMaxcore()` (or DEFAULT_BUILDER_STATE.maxcore) instead of
  // its argument → its own post-condition throws, or it emits 1600/2000 → red.
  it("every fan-out builder emits its argument, exactly once", () => {
    setLocalMaxcore(ACCESSOR);
    for (const [name, input] of Object.entries(fanoutInputs(FITTED))) {
      expect(maxcoreLines(input), name).toEqual([`%maxcore ${FITTED}`]);
    }
    for (const [name, input] of Object.entries(fanoutInputs(300))) {
      expect(maxcoreLines(input), name).toEqual(["%maxcore 300"]);
    }
  });

  it("refuses an argument that is not a positive whole number of MiB, before building", () => {
    for (const bad of [0, -300, 2300.5, Number.NaN]) {
      expect(() => buildReoptInput(SOURCE, CONFORMER, bad), String(bad)).toThrow(/positive whole number of MiB/);
      expect(() => buildOptTSInput(SOURCE, SEED, bad), String(bad)).toThrow(/positive whole number of MiB/);
    }
    expect(() => requireMaxcoreArgument(2300, "x")).not.toThrow();
  });
});

describe("the %maxcore post-condition (o27.3)", () => {
  const BUILT = "! r2SCAN-3c Opt\n%maxcore 2300\n* xyz 0 1\nN 0 0 0\n*\n";

  // CONTROL: make `assertFanoutMaxcore` a no-op → the throwing cases go red.
  it("throws for a builder that ignored its argument, emitted two lines, or none", () => {
    expect(() => assertFanoutMaxcore(BUILT, 2300, "t")).not.toThrow();
    expect(() => assertFanoutMaxcore(BUILT, 1600, "t"), "ignored its argument").toThrow(/%maxcore 1600 exactly once/);
    const twice = BUILT.replace("%maxcore 2300\n", "%maxcore 2300\n%maxcore 2300\n");
    expect(() => assertFanoutMaxcore(twice, 2300, "t"), "two lines").toThrow(/exactly once/);
    expect(() => assertFanoutMaxcore(BUILT.replace("%maxcore 2300\n", ""), 2300, "t"), "none").toThrow(/has none/);
    expect(() => assertFanoutMaxcore(BUILT.replace("%maxcore 2300", "%MaxCore 2300 end"), 2300, "t"), "not a bare directive").toThrow();
    expect(() => assertFanoutMaxcore(BUILT + "# %maxcore 9999\n", 2300, "t"), "a comment is not a line").not.toThrow();
  });
});
