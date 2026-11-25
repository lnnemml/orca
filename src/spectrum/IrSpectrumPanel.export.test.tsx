// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

// Same mocks as ModeAnimator.export.test.tsx: no WebGL, no native save dialog. The chart
// container is given width 0 so recharts (ResizeObserver) is not rendered — the table, the
// imaginary buttons and the animator are, which is all this wiring test needs.
vi.mock("../viewer/MoleculeViewer", () => ({
  MoleculeViewer: ({ xyzData }: { xyzData: string }) => <pre data-testid="viewer">{xyzData}</pre>,
}));
vi.mock("../charts/useContainerWidth", () => ({
  useContainerWidth: () => ({ ref: { current: null }, width: 0 }),
}));
vi.mock("../export/save", async (orig) => ({
  ...(await orig<typeof import("../export/save")>()),
  saveText: vi.fn(),
}));

import { IrSpectrumPanel } from "./IrSpectrumPanel";
import { saveText } from "../export/save";
import type { ParsedResults } from "../types";
import dex from "./__fixtures__/dexketoprofen-modes.json";

type Frequencies = NonNullable<ParsedResults["frequencies"]>;
type Vec3 = [number, number, number];
const save = vi.mocked(saveText);
const K = dex.frequencies_cm.findIndex((f) => Math.abs(f - 1752.7) < 0.5); // the C=O stretch
const ZERO_MODES = dex.frequencies_cm.filter((f) => f === 0).length;
const geometry = { elements: dex.elements, xyz_angstrom: dex.equilibrium_angstrom as Vec3[] };

function freqs(frequencies_cm: number[]): Frequencies {
  return {
    elements: dex.elements,
    frequencies_cm,
    imaginary_count: frequencies_cm.filter((f) => f < 0).length,
    zero_count: frequencies_cm.filter((f) => f === 0).length,
    is_linear: false,
    ir_intensity_km_mol: frequencies_cm.map(() => 1),
    n_modes: dex.n_modes,
    normal_modes: dex.normal_modes,
    temperature_k: null,
    scale_factor: null,
    unknown_sections: [],
  };
}
const mount = (f: Frequencies) =>
  render(<IrSpectrumPanel f={f} geometry={geometry} jobTitle="dexketoprofen freq" />);

beforeEach(() => {
  vi.useFakeTimers();
  save.mockReset();
  save.mockResolvedValue(true);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

async function click(el: HTMLElement) {
  await act(async () => {
    fireEvent.click(el);
  });
}

describe("IrSpectrumPanel → ModeAnimator label wiring", () => {
  it("a real mode is exported under the table row's # — NOT modeIndex + 1", async () => {
    expect(ZERO_MODES).toBe(6); // the fixture's first six modes are exact zeros
    const { container } = mount(freqs(dex.frequencies_cm));
    // The row for the C=O stretch, found by its wavenumber cell; its # is the first cell.
    const row = Array.from(container.querySelectorAll("tr.ir-row")).find(
      (r) => r.children[1].textContent === dex.frequencies_cm[K].toFixed(2),
    ) as HTMLElement;
    const tableNumber = row.children[0].textContent ?? "";
    expect(tableNumber).toBe(String(K - ZERO_MODES + 1)); // the test's own derivation
    expect(tableNumber).not.toBe(String(K + 1)); // the trap this guards

    await click(row);
    await click(screen.getByRole("button", { name: "+A .xyz" }));
    expect(save).toHaveBeenCalledTimes(1);
    const [name, text] = save.mock.calls[0];
    expect(name).toBe(`dexketoprofen_freq-mode-${tableNumber}-plusA.xyz`);
    expect(text.split("\n")[1]).toContain(`· mode ${tableNumber} ·`);
  });

  it("an imaginary mode (no # in the table) is exported as i1", async () => {
    const f = [...dex.frequencies_cm];
    f[ZERO_MODES] = -300; // the lowest real mode becomes the one imaginary mode
    mount(freqs(f));
    await click(screen.getByTitle("animate this mode — the reaction coordinate"));
    await click(screen.getByRole("button", { name: "−A .xyz" }));
    const [name, text] = save.mock.calls[0];
    expect(name).toBe("dexketoprofen_freq-mode-i1-minusA.xyz");
    expect(text.split("\n")[1]).toContain("· mode i1 ·");
    expect(text.split("\n")[1]).toContain("(imaginary)");
  });
});
