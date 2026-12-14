// @vitest-environment jsdom
/**
 * The "For SI…" dialog wired (ADR-021 B12 amendment, Part B), with the commands mocked: the typed
 * prefix upper-cased and checked, the equal-prefix warning that never closes Export, a refusal shown
 * verbatim with the plan reloaded, the busy state surviving a close, Export closed during the
 * dialog's re-parse, and the reserved-rows confirmation. Render correctness is Anton's live gate.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ message: vi.fn(async () => {}) }));
vi.mock("./save", () => ({
  siExportPlan: vi.fn(),
  siCheckPrefix: vi.fn(),
  exportGroupSi: vi.fn(),
  importSiCodes: vi.fn(),
  pickExportFolder: vi.fn(async () => "/home/anton/si"),
  pickIndexCsv: vi.fn(async () => "/home/anton/INDEX.csv"),
}));

import { invoke } from "@tauri-apps/api/core";
import type { Group, SiExportReport, SiPlan, SiPrefixCheck, SiSeedReport, SiUnitPlan } from "../types";
import { exportGroupSi, importSiCodes, siCheckPrefix, siExportPlan } from "./save";
import { SiExportDialog } from "./SiExportDialog";
import { useSiRun } from "./si-run";

const group: Group = { id: "root", name: "Sultones", parent_id: null, created_at: "2026-01-01" };

function unit(unit_id: string, name: string, uncoded: number, held: [string, number][], proposal: string | null): SiUnitPlan {
  const coded = held.reduce((n, [, c]) => n + c, 0);
  return {
    unit_id,
    name,
    codable: coded + uncoded,
    coded,
    uncoded,
    held: held.map(([prefix, count]) => ({ prefix, count })),
    proposal: proposal ? { prefix: proposal, allowed: true, blocked_by_job: null, new: held.length === 0 } : null,
    reason: proposal ? { kind: "from_group_name" } : { kind: "no_digits_in_name" },
  };
}

function plan(units: SiUnitPlan[], stale = 0): SiPlan {
  return {
    group_id: "root",
    group_name: "Sultones",
    units,
    stale: Array.from({ length: stale }, (_, i) => ({ job_id: `s${i}`, title: `stale ${i}`, code: `E4-26${i}`, reason: "old_parser_version" as const })),
  };
}

/** The backend's check: allowed, and new unless the prefix is in `held`. */
function answer(held: string[] = []) {
  return async (_g: string, unit_id: string, typed: string): Promise<SiPrefixCheck> => ({
    unit_id,
    typed,
    prefix: typed,
    allowed: true,
    new: !held.includes(typed),
    refusal: null,
    holder: null,
  });
}

const exportButton = () => screen.getByRole("button", { name: /Export…|Exporting…/ }) as HTMLButtonElement;

function mount() {
  return render(<SiExportDialog group={group} isRoot onClose={() => {}} />);
}

beforeEach(() => {
  useSiRun.setState({ running: null, last: null, openDialogs: 0 });
  vi.mocked(siCheckPrefix).mockImplementation(answer(["E1"]));
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("SiExportDialog", () => {
  it("shows a field only for a unit with uncoded jobs, upper-cases what is typed and checks it", async () => {
    vi.mocked(siExportPlan).mockResolvedValue(plan([unit("g1", "E1 minima", 0, [["E1", 311]], "E1"), unit("g5", "Stage 5", 2, [], "E5")]));
    mount();
    const field = (await screen.findByLabelText("Prefix for “Stage 5”")) as HTMLInputElement;
    expect(field.value).toBe("E5");
    expect(screen.queryByLabelText("Prefix for “E1 minima”"), "[ctl:coded_no_field]").toBeNull();
    fireEvent.change(field, { target: { value: "e6x" } });
    expect(field.value).toBe("E6X");
    await waitFor(() => expect(siCheckPrefix).toHaveBeenCalledWith("root", "g5", "E6X"));
    await screen.findByText("allowed — a new numbering");
  });

  // NEGATIVE CONTROL: put `sharedPrefixWarnings` into `exportGate` → red at [ctl:warning_not_gating].
  it("warns about two units on one new prefix and still lets Export run", async () => {
    vi.mocked(siExportPlan).mockResolvedValue(plan([unit("a", "Stage 5a", 2, [], "E5"), unit("b", "Stage 5b", 1, [], "E5")]));
    mount();
    await screen.findAllByText("allowed — a new numbering");
    fireEvent.click(screen.getByRole("checkbox", { name: /E5 has no codes yet/ }));
    expect(screen.getByRole("note").textContent).toContain("the export will refuse two groups on one prefix");
    expect(exportButton().disabled, "[ctl:warning_not_gating]").toBe(false);
  });

  // NEGATIVE CONTROLS: show a paraphrase instead of `String(e)` in `runSi` → red at [ctl:refusal_verbatim];
  // drop the `reload()` after the export → red at [ctl:plan_reload].
  it("shows an export refusal verbatim and reloads the plan", async () => {
    vi.mocked(siExportPlan).mockResolvedValue(plan([unit("g5", "Stage 5", 2, [["E1", 1]], "E1")]));
    const refusal = "invalid input: prefix E1 was given to 2 groups (a, b) and not every one of them already holds it";
    vi.mocked(exportGroupSi).mockRejectedValue(refusal);
    mount();
    await screen.findByText("allowed");
    await waitFor(() => expect(exportButton().disabled).toBe(false));
    await act(async () => fireEvent.click(exportButton()));
    expect((await screen.findByTestId("si-outcome")).textContent, "[ctl:refusal_verbatim]").toBe(refusal);
    await waitFor(() => expect(vi.mocked(siExportPlan).mock.calls.length, "[ctl:plan_reload]").toBe(2));
    expect(exportGroupSi).toHaveBeenCalledWith({ groupId: "root", destParent: "/home/anton/si", prefixes: { g5: "E1" }, newPrefixes: [], allowStale: false });
  });

  // NEGATIVE CONTROL: compute `busy` as `false` in the dialog → red at [ctl:busy_disables].
  it("is busy while an export runs, also after a close and reopen, and cannot start a second", async () => {
    vi.mocked(siExportPlan).mockResolvedValue(plan([unit("g5", "Stage 5", 2, [["E1", 1]], "E1")]));
    let finish: (v: SiExportReport) => void = () => {};
    vi.mocked(exportGroupSi).mockImplementation(() => new Promise<SiExportReport>((r) => (finish = r)));
    const first = mount();
    await screen.findByText("allowed");
    await waitFor(() => expect(exportButton().disabled).toBe(false));
    await act(async () => fireEvent.click(exportButton()));
    expect(screen.getByRole("status").textContent).toContain("An SI export is running");
    expect(exportButton().disabled, "[ctl:busy_disables]").toBe(true);
    expect((screen.getByRole("button", { name: "Import codes from INDEX.csv…" }) as HTMLButtonElement).disabled).toBe(true);

    first.unmount();
    mount();
    await screen.findByText("allowed");
    expect(screen.getByRole("status").textContent).toContain("An SI export is running");
    expect(exportButton().disabled, "[ctl:busy_disables] after a reopen").toBe(true);
    expect(exportGroupSi).toHaveBeenCalledTimes(1);

    await act(async () =>
      finish({ export_dir: "/home/anton/si/sultones-si-export", jobs: 3, coded: 3, new_codes: [], geometries: 1, skipped_live: 0, no_job_dir: 0, drafts: 0, stale_without_geometry: [] }),
    );
    expect((await screen.findByTestId("si-outcome")).textContent).toContain("/home/anton/si/sultones-si-export");
  });

  // NEGATIVE CONTROL: drop `reparsing` from the gate's run state → red at [ctl:reparse_disables].
  it("keeps Export closed while the re-parse it started runs, and reloads the plan after", async () => {
    vi.mocked(siExportPlan).mockResolvedValue(plan([unit("g5", "Stage 5", 2, [["E1", 1]], "E1")], 1));
    let finish: (v: unknown) => void = () => {};
    vi.mocked(invoke).mockImplementation(() => new Promise((r) => (finish = r)));
    mount();
    await screen.findByText("allowed");
    fireEvent.click(screen.getByRole("checkbox", { name: "Export anyway" }));
    await waitFor(() => expect(exportButton().disabled).toBe(false));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Re-parse first" })));
    expect(invoke).toHaveBeenCalledWith("reparse_stale_jobs");
    expect(exportButton().disabled, "[ctl:reparse_disables]").toBe(true);
    await act(async () => finish([]));
    await waitFor(() => expect(vi.mocked(siExportPlan).mock.calls.length).toBe(2));
  });

  // NEGATIVE CONTROL: make `needsReservedConfirmation` return false → red at [ctl:reserved_confirm].
  it("runs the import as a dry run first and asks before writing reserved rows", async () => {
    vi.mocked(siExportPlan).mockResolvedValue(plan([unit("g1", "E1 minima", 0, [["E1", 2]], "E1")]));
    const dry: SiSeedReport = { inserted: 609, unchanged: 0, reserved_missing_jobs: ["j-gone"], prefixes_spanning_roots: [] };
    vi.mocked(importSiCodes).mockResolvedValue(dry);
    mount();
    await screen.findByText("every job coded — no prefix needed");
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Import codes from INDEX.csv…" })));
    expect(importSiCodes).toHaveBeenCalledWith("/home/anton/INDEX.csv", true);
    await screen.findByText(/would be stored as reserved rows/);
    const importButton = screen.getByRole("button", { name: "Import" }) as HTMLButtonElement;
    expect(importButton.disabled, "[ctl:reserved_confirm]").toBe(true);
    fireEvent.click(screen.getByRole("checkbox", { name: /these rows are permanent/ }));
    expect(importButton.disabled).toBe(false);
    await act(async () => fireEvent.click(importButton));
    expect(importSiCodes).toHaveBeenLastCalledWith("/home/anton/INDEX.csv", false);
    await waitFor(() => expect(vi.mocked(siExportPlan).mock.calls.length).toBe(2));
  });
});
