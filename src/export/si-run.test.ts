/**
 * The window's SI run store (ADR-021 B12 amendment, Part B; Part B verifier LOW-2). A second start
 * while one runs here is refused **visibly**: recorded as `last` (the dialog shows it), not thrown
 * into the dialog's `catch` and lost.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-dialog", () => ({ message: vi.fn(async () => {}) }));

import { SI_RUN_REFUSAL } from "./si-dialog";
import { runSi, useSiRun } from "./si-run";

beforeEach(() => {
  useSiRun.setState({ running: null, last: null, openDialogs: 0 });
});

describe("runSi", () => {
  // NEGATIVE CONTROL: restore the bare `throw new Error(...)` before the `try` (no `setState`) → red at
  // [ctl:run_busy_visible].
  it("records a second start as a refused outcome and leaves the run already going alone", async () => {
    useSiRun.setState({ running: { kind: "export", groupId: "g1" } });
    const task = vi.fn(async () => "x");
    await expect(runSi("import", "g2", task)).rejects.toThrow(SI_RUN_REFUSAL);
    expect(task).not.toHaveBeenCalled();
    expect(useSiRun.getState().last, "[ctl:run_busy_visible]").toEqual({ groupId: "g2", ok: false, text: SI_RUN_REFUSAL });
    expect(useSiRun.getState().running).toEqual({ kind: "export", groupId: "g1" });
  });

  it("runs the task and records its outcome when nothing runs", async () => {
    await expect(runSi("import", "g1", async () => 7, (n) => `got ${n}`)).resolves.toBe(7);
    expect(useSiRun.getState().last).toEqual({ groupId: "g1", ok: true, text: "got 7" });
    expect(useSiRun.getState().running).toBeNull();
  });
});
