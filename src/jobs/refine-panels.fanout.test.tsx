// @vitest-environment jsdom
/**
 * ADR-024 o27 at panel level for the three navigating refines (the 2D surface, the NEB band, the 1D
 * scan profile): each preselects its source's target, fits the child for the target selected at the
 * click, and OPENS the child with auto-run on that same target (`onOpenAndRun`) — it never submits
 * itself. The charts and the 3D viewer are stubs; the 2D contour stub exposes one node to click.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactElement } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => null }));
vi.mock("../charts/useContainerWidth", () => ({ useContainerWidth: () => ({ ref: { current: null }, width: 600 }) }));
vi.mock("../scan/ContourPlot", () => ({
  ContourPlot: ({ onNodeClick }: { onNodeClick: (i1: number, i2: number) => void }) => (
    <button onClick={() => onNodeClick(0, 1)}>node (0, 1)</button>
  ),
}));

import { ScanSurface2dPanel } from "../scan/ScanSurface2dPanel";
import { NebBandPanel } from "../reactions/NebBandPanel";
import { ScanProfilePanel } from "../scan/ScanProfilePanel";
import { fakeTauri, makeJob, UNI_FITTED } from "./fanout-test-fixtures";
import type { Job, NebResults, ScanProfileJson } from "../types";

const SOURCE_INPUT = "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 0\nC 0 0 1.8\n*\n";
const SOURCE: Job = makeJob({ id: "src", title: "scan", status: "parsed", input_content: SOURCE_INPUT, backend_id: "p-uni" });
const GEOM = (z: number) => ({ elements: ["N", "C"], xyz_angstrom: [[0, 0, 0], [0, 0, z]] as [number, number, number][] });

const DAT_2X2 = ["1.5 1.5 -1.00", "1.5 2.0 -0.99", "2.0 1.5 -0.98", "2.0 2.0 -0.97"].join("\n");
const NEB: NebResults = {
  iterations: [
    {
      index: 0,
      images: [
        { distance_ang: 0, energy_eh: 0 },
        { distance_ang: 1, energy_eh: 0.02 },
        { distance_ang: 2, energy_eh: 0 },
      ],
      barrier_eh: 0.02,
      climbing_image: 1,
    },
  ],
  mep: [
    { distance_ang: 0, energy_eh: 0 },
    { distance_ang: 1, energy_eh: 0.02 },
    { distance_ang: 2, energy_eh: 0 },
  ],
  final_barrier_eh: 0.02,
  ts_geometry: GEOM(2.0),
  ts_energy_eh: -1,
} as unknown as NebResults; // image fields per the reader; the panel only plots them
const SCAN: ScanProfileJson = {
  kind: "B",
  atoms: [0, 1],
  coordinate_unit: "Å",
  points: [
    { coordinate: 1.5, energy_act_eh: -1.0, energy_scf_eh: -1.0 },
    { coordinate: 2.0, energy_act_eh: -0.98, energy_scf_eh: -0.98 },
    { coordinate: 2.5, energy_act_eh: -0.99, energy_scf_eh: -0.99 },
  ],
};

type Opened = [string, string | null][];

const PANELS: Record<string, { render: (open: (id: string, t: string | null) => void) => ReactElement; trigger: () => Promise<HTMLElement> }> = {
  "2D surface": {
    render: (open) => <ScanSurface2dPanel jobId="src" jobTitle="scan" sourceBackendId="p-uni" onOpenAndRun={open} />,
    trigger: () => screen.findByRole("button", { name: "node (0, 1)" }),
  },
  "NEB band": {
    render: (open) => <NebBandPanel neb={NEB} jobId="src" jobTitle="scan" sourceBackendId="p-uni" onOpenAndRun={open} />,
    trigger: () => screen.findByRole("button", { name: "Refine TS with OptTS" }),
  },
  "1D scan profile": {
    render: (open) => (
      <ScanProfilePanel scan={SCAN} referenceElements={["N", "C"]} jobId="src" jobTitle="scan" sourceBackendId="p-uni" onOpenAndRun={open} />
    ),
    trigger: async () => {
      const b = await screen.findByRole("button", { name: "Refine with OptTS (Stage E)" });
      await waitFor(() => expect((b as HTMLButtonElement).disabled).toBe(false));
      return b;
    },
  },
};

function tauri(over: Parameters<typeof fakeTauri>[1] = {}) {
  return fakeTauri(
    { src: SOURCE },
    {
      read_scan_surface: () => ({ dat_text: DAT_2X2, geometries: [GEOM(1.5), GEOM(1.6), GEOM(1.7), GEOM(1.8)] }),
      read_scan_geometries: () => [GEOM(1.5), GEOM(2.0), GEOM(2.5)],
      read_neb_geometries: () => null,
      ...over,
    },
  );
}

const runOn = () => screen.getByRole("combobox", { name: "Run the fan-out on" }) as HTMLSelectElement;

beforeEach(() => invokeMock.mockReset());
afterEach(cleanup);

describe.each(Object.keys(PANELS))("%s refine (ADR-024 o27.4.3)", (name) => {
  const p = PANELS[name];

  // CONTROLS: hard-code `readTarget: () => ({ target: null, … })` in the panel, or read the select
  // after the source read's await (in `runOptTsRefine`) → the fit and the open go to Local → red.
  it("fits for the source's preselected target and opens the child to run there", async () => {
    const t = tauri();
    invokeMock.mockImplementation(t.impl);
    const opened: Opened = [];
    render(p.render((id, target) => opened.push([id, target])));
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(await p.trigger());
    await waitFor(() => expect(opened).toEqual([["child-1", "p-uni"]]));
    expect(t.of("fitted_maxcore")).toEqual([{ target: "p-uni" }]);
    expect(String(t.of("create_optts_job")[0].inputContent)).toContain(`%maxcore ${UNI_FITTED}\n`);
    expect(t.of("submit_job"), "the detail submits, not the panel").toEqual([]);
    expect(t.of("set_setting")).toEqual([]);
  });

  it("uses the target selected at the click, not one chosen while the source is read", async () => {
    let release: (job: Job) => void = () => {};
    let armed = false;
    const t = tauri({
      // Armed just before the click: the click's read of the source is held until released.
      get_job: () => (armed ? ((armed = false), new Promise<Job>((r) => (release = r))) : SOURCE),
    });
    invokeMock.mockImplementation(t.impl);
    const opened: Opened = [];
    render(p.render((id, target) => opened.push([id, target])));
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    const trigger = await p.trigger();
    await act(async () => {});
    armed = true;
    fireEvent.click(trigger);
    await waitFor(() => expect(armed).toBe(false));
    fireEvent.change(runOn(), { target: { value: "" } }); // switches to Local mid-flight
    await act(async () => release(SOURCE));
    await waitFor(() => expect(opened).toHaveLength(1));
    expect(opened[0][1]).toBe("p-uni");
    expect(t.of("fitted_maxcore")).toEqual([{ target: "p-uni" }]);
  });

  it("a refused fit creates nothing and opens nothing", async () => {
    const t = tauri({ fitted_maxcore: () => Promise.reject("backend error: server profile uni is not a run target: not verified") });
    invokeMock.mockImplementation(t.impl);
    const opened: Opened = [];
    render(p.render((id, target) => opened.push([id, target])));
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(await p.trigger());
    await waitFor(() => expect(screen.getByText(/could not prepare a job for uni/)).toBeTruthy());
    expect(screen.getByText(/no job was created/)).toBeTruthy();
    expect(t.of("create_optts_job")).toEqual([]);
    expect(opened).toEqual([]);
  });
});
