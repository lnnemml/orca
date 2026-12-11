// @vitest-environment jsdom
/**
 * The 2D surface panel hands the contour its node label (ADR-031 §8, L4 Part B): "точка N", N the
 * point-file / `.dat` row (`grid.nodeRow`). The contour is a stub that shows each node's label, so the
 * panel's wiring is what is under test; how plotly draws the hover is Anton's live gate.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => null }));
vi.mock("../scan/ContourPlot", () => ({
  ContourPlot: ({ axis1, axis2, nodeLabel }: { axis1: number[]; axis2: number[]; nodeLabel: (i1: number, i2: number) => string }) => (
    <ul>
      {axis1.flatMap((_, i1) => axis2.map((_, i2) => <li key={`${i1}-${i2}`} data-testid={`node-${i1}-${i2}`}>{nodeLabel(i1, i2)}</li>))}
    </ul>
  ),
}));

import { ScanSurface2dPanel } from "./ScanSurface2dPanel";
import { fakeTauri, makeJob } from "../jobs/fanout-test-fixtures";

const SOURCE = makeJob({ id: "src", title: "scan", status: "parsed", input_content: "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 0\nC 0 0 1.8\n*\n" });
const GEOM = (z: number) => ({ elements: ["N", "C"], xyz_angstrom: [[0, 0, 0], [0, 0, z]] as [number, number, number][] });
const DAT_2X3 = ["1.5 1.5 -1.00", "1.5 2.0 -0.99", "1.5 2.5 -0.98", "2.0 1.5 -0.98", "2.0 2.0 -0.97", "2.0 2.5 -0.96"].join("\n");

beforeEach(() => invokeMock.mockReset());
afterEach(cleanup);

describe("ScanSurface2dPanel — the node tooltip", () => {
  // CONTROL: pass `nodeLabel={(i1, i2) => scanPointLabel(grid.nodeRow(i1, i2))}` (unshifted) or label by
  // `i1 * 3 + i2` → red.
  it("labels each node with its point-file row: 'точка N'", async () => {
    const t = fakeTauri({ src: SOURCE }, { read_scan_surface: () => ({ dat_text: DAT_2X3, geometries: [1, 2, 3, 4, 5, 6].map((z) => GEOM(z)) }) });
    invokeMock.mockImplementation(t.impl);
    render(<ScanSurface2dPanel jobId="src" jobTitle="scan" sourceBackendId={null} onOpenAndRun={() => {}} />);
    expect((await screen.findByTestId("node-0-0")).textContent).toBe("точка 1");
    // 2 × 3 grid, row-major, coordinate 1 outer: node (1, 0) is the 4th point file.
    expect(screen.getByTestId("node-0-2").textContent).toBe("точка 3");
    expect(screen.getByTestId("node-1-0").textContent).toBe("точка 4");
    expect(screen.getByTestId("node-1-2").textContent).toBe("точка 6");
  });
});
