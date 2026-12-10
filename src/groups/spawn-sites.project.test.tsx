// @vitest-environment jsdom
/**
 * The five derived-spawn sites hand the active project's verified root to their destination picker
 * (ADR-030 §2.2, U2). `useGroupPicker` exposes it (`useGroupPicker.test.tsx`); this file pins the
 * per-site passthrough — each mount's `<GroupPicker projectRootId>` — with the hook and the picker
 * stubbed, so a site that drops the prop goes red. The panels' own behaviour is tested elsewhere.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactElement } from "react";
import { cleanup, render, screen } from "@testing-library/react";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => null }));
vi.mock("../charts/useContainerWidth", () => ({ useContainerWidth: () => ({ ref: { current: null }, width: 600 }) }));
vi.mock("../scan/ContourPlot", () => ({ ContourPlot: () => null }));
vi.mock("../screens/OutputViewer", () => ({ OutputViewer: () => null }));
vi.mock("../convergence/ConvergenceDashboard", () => ({ ConvergenceDashboard: () => null }));

/** The root the stubbed hook reports; every site must pass exactly this to its picker. */
const ROOT = "root-sentinel";
vi.mock("./useGroupPicker", () => ({
  useJobGroupId: () => null,
  createSubgroup: async () => ({ id: "x", name: "x", parent_id: null, created_at: "" }),
  useGroupPicker: () => ({
    groups: [],
    pickedGroupId: null,
    sourceGroupId: null,
    recent: [],
    projectRootId: "root-sentinel",
    onChange: () => {},
    onCreateSubgroup: async () => "x",
    assignPicked: async () => {},
  }),
}));
vi.mock("./GroupPicker", () => ({
  GroupPicker: (p: { "aria-label"?: string; projectRootId?: string | null }) => (
    <div data-testid="picker" aria-label={p["aria-label"]} data-root={String(p.projectRootId ?? "absent")} />
  ),
}));

import ENSEMBLE from "../scene/__fixtures__/butane.finalensemble.xyz?raw";
import { ScanSurface2dPanel } from "../scan/ScanSurface2dPanel";
import { NebBandPanel } from "../reactions/NebBandPanel";
import { ScanProfilePanel } from "../scan/ScanProfilePanel";
import { ConnectivityPanel } from "../spectrum/ConnectivityPanel";
import { JobDetailScreen } from "../screens/JobDetailScreen";
import { fakeTauri, makeJob } from "../jobs/fanout-test-fixtures";
import type { Job, NebResults, ParsedResults, ScanProfileJson } from "../types";

const GEOM = (z: number) => ({ elements: ["N", "C"], xyz_angstrom: [[0, 0, 0], [0, 0, z]] as [number, number, number][] });
const SOURCE: Job = makeJob({ id: "src", title: "scan", status: "parsed", input_content: "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 0\nC 0 0 1.8\n*\n" });
const TS: Job = makeJob({ id: "ts", title: "TS", status: "parsed", input_content: "! r2SCAN-3c OptTS Freq\n* xyz 0 1\nN 0 0 0\nC 2 0 0\n*\n" });
const FIRST = ENSEMBLE.split(/\r?\n/).slice(2, 16).join("\n");
const GOAT: Job = makeJob({ id: "goat", title: "butane GOAT", status: "parsed", input_content: `! XTB GOAT\n* xyz 0 1\n${FIRST}\n*\n` });

const image = (d: number, e: number) => ({ distance_ang: d, energy_eh: e });
const NEB = {
  iterations: [{ index: 0, images: [image(0, 0), image(1, 0.02), image(2, 0)], barrier_eh: 0.02, climbing_image: 1 }],
  mep: [image(0, 0), image(1, 0.02), image(2, 0)],
  final_barrier_eh: 0.02,
  ts_geometry: GEOM(2.0),
  ts_energy_eh: -1,
} as unknown as NebResults; // only the fields the panel plots
const SCAN: ScanProfileJson = {
  kind: "B",
  atoms: [0, 1],
  coordinate_unit: "Å",
  points: [1.5, 2.0, 2.5].map((c, i) => ({ coordinate: c, energy_act_eh: -1 + 0.01 * i, energy_scf_eh: -1 + 0.01 * i })),
};
const IDENTITY6 = Array.from({ length: 36 }, (_, i) => (i % 7 === 0 ? 1 : 0));
const RESULTS = {
  final_energy_eh: -1,
  final_geometry: { elements: ["N", "C"], xyz_angstrom: [[0, 0, 0], [2, 0, 0]] },
  frequencies: { imaginary_count: 1, frequencies_cm: [-500, 0, 0, 0, 0, 0], normal_modes: IDENTITY6, n_modes: 6 },
} as unknown as ParsedResults; // a partial fixture: the panel reads only these fields

const SITES: Record<string, { el: ReactElement; label: string }> = {
  "2D surface (ScanSurface2dPanel)": {
    el: <ScanSurface2dPanel jobId="src" jobTitle="scan" sourceBackendId={null} onOpenAndRun={() => {}} />,
    label: "Destination group for the refined child",
  },
  "NEB band (NebBandPanel)": {
    el: <NebBandPanel neb={NEB} jobId="src" jobTitle="scan" sourceBackendId={null} onOpenAndRun={() => {}} />,
    label: "Destination group for the refined child",
  },
  "1D scan (ScanProfilePanel)": {
    el: <ScanProfilePanel scan={SCAN} referenceElements={["N", "C"]} jobId="src" jobTitle="scan" sourceBackendId={null} onOpenAndRun={() => {}} />,
    label: "Destination group for the refined child",
  },
  "Connectivity (ConnectivityPanel)": {
    el: <ConnectivityPanel tsJobId="ts" tsJobTitle="TS" results={RESULTS} sourceBackendId={null} onOpenJob={() => {}} />,
    label: "Destination group for the connectivity children",
  },
  "DFT re-opt (JobDetailScreen)": {
    el: (
      <JobDetailScreen
        jobId="goat"
        autoRun={false}
        runTarget={null}
        onBack={() => {}}
        onIterate={() => {}}
        onUseConformer={() => {}}
        onOpenJob={() => {}}
        onOpenAndRun={() => {}}
      />
    ),
    label: "Destination group for the re-opt children",
  },
};

beforeEach(() => {
  localStorage.clear();
  const t = fakeTauri(
    { src: SOURCE, ts: TS, goat: GOAT },
    {
      read_scan_surface: () => ({
        dat_text: ["1.5 1.5 -1.00", "1.5 2.0 -0.99", "2.0 1.5 -0.98", "2.0 2.0 -0.97"].join("\n"),
        geometries: [GEOM(1.5), GEOM(1.6), GEOM(1.7), GEOM(1.8)],
      }),
      read_scan_geometries: () => [GEOM(1.5), GEOM(2.0), GEOM(2.5)],
      read_neb_geometries: () => null,
      read_job_ensemble: () => ENSEMBLE,
      read_conformer_reoptimization: () => ({ source_job_id: "goat", children: [], freq_requested_count: 0, mode_inconsistent: false }),
    },
  );
  invokeMock.mockReset();
  invokeMock.mockImplementation(t.impl);
});
afterEach(cleanup);

describe.each(Object.keys(SITES))("%s", (name) => {
  it("passes the hook's verified project root to its destination picker", async () => {
    const site = SITES[name];
    render(site.el);
    const picker = await screen.findByLabelText(site.label);
    expect(picker.getAttribute("data-root")).toBe(ROOT);
  });
});
