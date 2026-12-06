// @vitest-environment jsdom
/**
 * The SOLVATOR cluster panel (W1-S Part B), rendered with `invoke` mocked: the gate (no invoke for a
 * non-SOLVATOR input or a non-terminal status), `null` → hidden, a refused cluster → the error
 * banner with its message, a cluster → the header and the viewer.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";

import type { SolvatorCluster } from "../types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => <div data-testid="viewer" /> }));

import { SolvatorClusterPanel } from "./SolvatorClusterPanel";

const SOLVATOR_INPUT = "! XTB ALPB(DMF)\n%SOLVATOR NSOLV 4 END\n* xyz 0 1\nK 0 0 0\n*\n";
const PLAIN_INPUT = "! XTB ALPB(DMF) Opt\n* xyz 0 1\nK 0 0 0\n*\n";
const CLUSTER: SolvatorCluster = {
  source: "property_txt",
  elements: ["K", "O", "H", "H"],
  xyz_angstrom: [
    [0, 0, 0],
    [-2.7, 0, 0],
    [-3.2, 0.75, 0],
    [-3.2, -0.75, 0],
  ],
  solute_atoms: 1,
  solvent_atoms: 3,
  solute_max_delta_angstrom: 1.1289,
};

afterEach(() => {
  cleanup();
  invokeMock.mockReset();
});

function panel(inputContent: string, status = "completed") {
  return render(<SolvatorClusterPanel jobId="job-1" jobTitle="t" inputContent={inputContent} status={status} />);
}

describe("SolvatorClusterPanel", () => {
  it("does not invoke for a non-SOLVATOR input", async () => {
    invokeMock.mockResolvedValue(CLUSTER);
    const { container } = panel(PLAIN_INPUT);
    await new Promise((r) => setTimeout(r, 0));
    expect(invokeMock).not.toHaveBeenCalled();
    expect(container.innerHTML).toBe("");
  });

  it("does not invoke before the job has finished", async () => {
    invokeMock.mockResolvedValue(CLUSTER);
    panel(SOLVATOR_INPUT, "running");
    await new Promise((r) => setTimeout(r, 0));
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("reads the cluster once and shows the header and the viewer", async () => {
    invokeMock.mockResolvedValue(CLUSTER);
    panel(SOLVATOR_INPUT, "parsed");
    await screen.findByTestId("viewer");
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("read_solvator_cluster", { id: "job-1" });
    expect(screen.getByText(/4 atoms — solute 1 \+ solvent 3 · from input\.property\.txt/)).toBeTruthy();
    expect(screen.getByTestId("solute-moved").textContent).toBe("solute moved max Δ 1.129 Å");
    expect(screen.getByText("Save .xyz")).toBeTruthy();
  });

  it("is hidden when there is no cluster file (null)", async () => {
    invokeMock.mockResolvedValue(null);
    const { container } = panel(SOLVATOR_INPUT);
    await waitFor(() => expect(invokeMock).toHaveBeenCalledTimes(1));
    await new Promise((r) => setTimeout(r, 0));
    expect(container.innerHTML).toBe("");
  });

  it("shows a refused cluster's named error in a banner", async () => {
    invokeMock.mockRejectedValue(
      "parse error: SOLVATOR cluster: solvent row 27 (C) has its nearest neighbour at 1.889× the covalent-radius sum",
    );
    panel(SOLVATOR_INPUT);
    const banner = await screen.findByText(/could not be shown/);
    expect(banner.className).toContain("banner err");
    expect(banner.textContent).toContain("solvent row 27 (C)");
  });
});
