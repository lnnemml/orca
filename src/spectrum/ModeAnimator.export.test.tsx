// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

// 3Dmol needs WebGL (no jsdom): the viewer is replaced by a <pre> that prints the exact
// xyz it was handed — so "what is on screen" is a string the test can compare the file to.
vi.mock("../viewer/MoleculeViewer", () => ({
  MoleculeViewer: ({ xyzData }: { xyzData: string }) => <pre data-testid="viewer">{xyzData}</pre>,
}));
vi.mock("../export/save", async (orig) => ({
  ...(await orig<typeof import("../export/save")>()),
  saveText: vi.fn(),
}));
// Real implementations, wrapped so one call can be made to throw (a post-condition failure).
vi.mock("./mode-export", async (orig) => {
  const actual = await orig<typeof import("./mode-export")>();
  return {
    ...actual,
    modeFrameExportXyz: vi.fn(actual.modeFrameExportXyz),
    modeTurningPointXyz: vi.fn(actual.modeTurningPointXyz),
  };
});

import { ModeAnimator } from "./ModeAnimator";
import { modeDisplacements, modeFrameXyz, PHASE_FRAMES } from "./mode";
import { modeTableLabel, modeTurningPointXyz } from "./mode-export";
import { saveText } from "../export/save";
import dex from "./__fixtures__/dexketoprofen-modes.json";

type Vec3 = [number, number, number];
const eq = dex.equilibrium_angstrom as Vec3[];
const K = dex.frequencies_cm.findIndex((f) => Math.abs(f - 1752.7) < 0.5);
const disp = modeDisplacements(dex.normal_modes, dex.n_modes, K);
const label = modeTableLabel(K, dex.frequencies_cm);
const save = vi.mocked(saveText);

const baseProps = {
  elements: dex.elements,
  equilibrium: eq,
  referenceElements: dex.elements,
  normalModes: dex.normal_modes,
  nModes: dex.n_modes,
  modeIndex: K,
  frequencyCm: dex.frequencies_cm[K],
  jobTitle: "dexketoprofen freq",
  modeLabel: label,
};
const K2 = K + 1; // another real mode (the fixture has no zero modes past index 5)
const otherMode = {
  modeIndex: K2,
  frequencyCm: dex.frequencies_cm[K2],
  modeLabel: modeTableLabel(K2, dex.frequencies_cm),
};
function mount() {
  return render(<ModeAnimator {...baseProps} />);
}
const frameBtn = () => screen.getByRole("button", { name: "frame .xyz" }) as HTMLButtonElement;
const body = (xyz: string) => xyz.replace(/\n$/, "").split("\n").slice(2);
const viewerXyz = () => screen.getByTestId("viewer").textContent ?? "";

/** Advance the 24 fps timer by `n` ticks inside act. */
function tick(n: number) {
  act(() => {
    vi.advanceTimersByTime(Math.ceil((n * 1000) / 24));
  });
}
async function click(el: HTMLElement) {
  await act(async () => {
    fireEvent.click(el);
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  save.mockReset();
  save.mockResolvedValue(true);
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("ModeAnimator — frame export (WYSIWYG)", () => {
  it("the frame button is disabled while playing, enabled once paused", () => {
    mount();
    expect(frameBtn().disabled).toBe(true);
    expect(frameBtn().title).toMatch(/pause first/i);
    fireEvent.click(screen.getByTitle("Pause"));
    expect(frameBtn().disabled).toBe(false);
  });

  it("saves exactly the frame on screen, at the CURRENT amplitude and phase", async () => {
    mount();
    // Change the amplitude while playing, then let the timer run and pause on step 7.
    fireEvent.change(screen.getByLabelText(/mode amplitude/), { target: { value: "0.3" } });
    tick(7);
    fireEvent.click(screen.getByTitle("Pause"));
    const onScreen = viewerXyz();
    // The test's own derivation of "step 7 at A = 0.3" — not read back from the component.
    const expected = modeFrameXyz(dex.elements, eq, disp, 0.3, 7 / PHASE_FRAMES);
    expect(body(onScreen)).toEqual(body(expected));

    await click(frameBtn());
    expect(save).toHaveBeenCalledTimes(1);
    const [name, text, ext] = save.mock.calls[0];
    expect(ext).toBe("xyz");
    expect(name).toBe(`dexketoprofen_freq-mode-${label}-frame.xyz`);
    expect(body(text)).toEqual(body(onScreen)); // file rows == what the viewer shows
    expect(body(text)).toEqual(body(expected)); // and == the independent derivation
    expect(text.split("\n")[1]).toContain("phase 0.1750");
    expect(text.split("\n")[1]).toContain(`mode ${label}`);
    // the default amplitude (0.18) would have given different rows — the slider value was used
    expect(body(text)).not.toEqual(body(modeFrameXyz(dex.elements, eq, disp, 0.18, 7 / PHASE_FRAMES)));
  });

  it("±A save the turning-point text under the plusA / minusA stems, even while playing", async () => {
    mount();
    expect(screen.getByRole("button", { name: "+A .xyz" }).hasAttribute("disabled")).toBe(false);
    await click(screen.getByRole("button", { name: "+A .xyz" }));
    await click(screen.getByRole("button", { name: "−A .xyz" }));
    expect(save).toHaveBeenCalledTimes(2);
    const input = {
      elements: dex.elements,
      equilibrium: eq,
      disp,
      amplitudeAngstrom: 0.18,
      modeLabel: label,
      frequencyCm: dex.frequencies_cm[K],
      jobTitle: "dexketoprofen freq",
    };
    expect(save.mock.calls[0][0]).toBe(`dexketoprofen_freq-mode-${label}-plusA.xyz`);
    expect(save.mock.calls[0][1]).toBe(modeTurningPointXyz(input, "plusA"));
    expect(save.mock.calls[1][0]).toBe(`dexketoprofen_freq-mode-${label}-minusA.xyz`);
    expect(save.mock.calls[1][1]).toBe(modeTurningPointXyz(input, "minusA"));
    expect(save.mock.calls[0][1].split("\n")[1]).toContain("displacement +0.180 Å");
    expect(save.mock.calls[1][1].split("\n")[1]).toContain("displacement -0.180 Å");
  });
});

describe("ModeAnimator — export failures are loud, a cancel is not", () => {
  it("a post-condition throw shows an inline error and logs it", async () => {
    vi.mocked(modeTurningPointXyz).mockImplementationOnce(() => {
      throw new Error("mode export: written max atomic displacement 0.1 Å ≠ stated 0.18 Å");
    });
    mount();
    await click(screen.getByRole("button", { name: "+A .xyz" }));
    expect(screen.getByText(/Export failed: .*≠ stated/)).toBeTruthy();
    expect(save).not.toHaveBeenCalled(); // nothing is written when the check fails
    expect(console.error).toHaveBeenCalledWith("[export]", expect.any(Error));
  });

  it("a saveText rejection shows the inline error; the next successful export clears it", async () => {
    save.mockRejectedValueOnce(new Error("disk full"));
    mount();
    await click(screen.getByRole("button", { name: "−A .xyz" }));
    expect(screen.getByText(/Export failed: disk full/)).toBeTruthy();
    await click(screen.getByRole("button", { name: "−A .xyz" })); // resolves true now
    expect(screen.queryByText(/Export failed/)).toBeNull();
  });

  it("a cancelled save dialog (saveText → false) shows nothing", async () => {
    save.mockResolvedValue(false);
    mount();
    await click(screen.getByRole("button", { name: "+A .xyz" }));
    expect(save).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/Export failed/)).toBeNull();
    expect(console.error).not.toHaveBeenCalled();
  });

  it("switching modes clears a showing export error", async () => {
    save.mockRejectedValueOnce(new Error("disk full"));
    const { rerender } = mount();
    await click(screen.getByRole("button", { name: "+A .xyz" }));
    expect(screen.getByText(/Export failed: disk full/)).toBeTruthy();
    rerender(<ModeAnimator {...baseProps} {...otherMode} />);
    expect(screen.queryByText(/Export failed/)).toBeNull();
  });

  it("an export that fails AFTER the mode changed shows no banner under the new mode", async () => {
    let rejectSave: (e: Error) => void = () => {};
    save.mockReturnValueOnce(new Promise<boolean>((_, rej) => (rejectSave = rej)));
    const { rerender } = mount();
    await click(screen.getByRole("button", { name: "+A .xyz" })); // in flight
    rerender(<ModeAnimator {...baseProps} {...otherMode} />);
    await act(async () => {
      rejectSave(new Error("late failure"));
    });
    expect(screen.queryByText(/Export failed/)).toBeNull();
  });
});
