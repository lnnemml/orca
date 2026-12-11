import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import type { Job, ScanSurface2d } from "../types";
import { runOptTsRefine, type OpenAndRun } from "../jobs/fanout-refine";
import { FanoutRunOn, runsOnText, tauriFanoutDeps, useFanoutTarget } from "../jobs/fanout-hooks";
import {
  OptTSMethodPicker,
  useSourceIsXtb,
  type OptTSMethodOverride,
} from "../input-builder/OptTSMethodPicker";
import { HARTREE_TO_KCAL } from "../units";
import { GroupPicker } from "../groups/GroupPicker";
import { useGroupPicker, useJobGroupId } from "../groups/useGroupPicker";
import { createOptTsJob } from "../jobs/lineage";
import { scanPointLabel } from "../jobs/lineage-ref";
import { parseScanSurface2d, surfaceNodeSeed } from "./scanSurface2d";
import { ContourPlot } from "./ContourPlot";

/**
 * The 2D relaxed-surface-scan viewer (Phase 4.5 Stage 4b) — a filled contour / heatmap of the
 * PES over the two scanned coordinates, with clickable grid nodes that hand THAT node's geometry
 * to OptTS (the source-agnostic refine engine, reusing `ScanProfilePanel`'s handoff verbatim).
 * Routed (from `JobDetailScreen`) when the job's INPUT is a 2-coordinate scan — a 2D scan has no
 * `results.scan` (the 1D reader stands down on the 3-column `.dat`), so this reads its own data
 * via the file-gated `read_scan_surface`, independent of the results row.
 *
 * **No auto-pick.** The global maximum of a stepwise-capable surface is a stepwise CORNER, not the
 * concerted transition state — so nothing is preselected; the researcher reads the surface and
 * clicks the col. The corner labels are orientation facts (bond lengths), never a TS claim.
 *
 * **Identity seam (the MAIN RISK):** a clicked node `(i1, i2)` → `grid.nodeRow` (1-based, row-major
 * outer=coord1) → `geometries[row-1]`. A **count assert** (`geometries.length === N₁×N₂`) gates the
 * handoff off a partial run — a missing point file disables click-to-refine rather than seeding
 * OptTS from the wrong geometry.
 */
export function ScanSurface2dPanel({
  jobId,
  jobTitle,
  sourceBackendId,
  onOpenAndRun,
}: {
  jobId: string;
  jobTitle: string;
  /** Where this scan ran: the refine's preselected "Run on" (ADR-024 o27.2). */
  sourceBackendId: string | null;
  /** Open the refined child with auto-run on `target` — the detail submits it (o27.4.3, o27.12.1). */
  onOpenAndRun: OpenAndRun;
}) {
  // undefined = loading; null = no surface (absent .dat); else the payload.
  const [surface, setSurface] = useState<ScanSurface2d | null | undefined>(undefined);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [refining, setRefining] = useState(false);
  const [refineError, setRefineError] = useState<string | null>(null);
  // OptTS method override (default = inherit → `{}` → byte-identical). `sourceIsXtb` drives
  // the "pick a DFT level" note.
  const [methodOverride, setMethodOverride] = useState<OptTSMethodOverride>({});
  const sourceIsXtb = useSourceIsXtb(jobId);

  // 2b group picker — default = THIS scan job's group; rides the OptTS child's create.
  const picker = useGroupPicker(useJobGroupId(jobId));
  // The refine's "Run on" (ADR-024 o27.2): this scan's own target preselected. Above the grid, since
  // the trigger is a node click.
  const runOn = useFanoutTarget(sourceBackendId);

  useEffect(() => {
    let live = true;
    invoke<ScanSurface2d | null>("read_scan_surface", { id: jobId })
      .then((s) => {
        if (live) setSurface(s);
      })
      .catch((e) => {
        if (live) {
          setSurface(null);
          setLoadError(String(e));
        }
      });
    return () => {
      live = false;
    };
  }, [jobId]);

  if (surface === undefined) {
    return (
      <div className="scan-surface-panel">
        <div className="scan-head">2D relaxed surface scan</div>
        <div className="muted">Loading surface…</div>
      </div>
    );
  }
  if (loadError) {
    return (
      <div className="scan-surface-panel">
        <div className="scan-head">2D relaxed surface scan</div>
        <div className="banner err">Could not read the scan surface: {loadError}</div>
      </div>
    );
  }
  if (!surface) {
    return (
      <div className="scan-surface-panel">
        <div className="scan-head">2D relaxed surface scan</div>
        <div className="muted">
          No surface yet — <code>input.relaxscanact.dat</code> is absent (run the scan).
        </div>
      </div>
    );
  }

  const grid = parseScanSurface2d(surface.dat_text);
  if (!grid) {
    return (
      <div className="scan-surface-panel">
        <div className="scan-head">2D relaxed surface scan</div>
        <div className="banner warn">
          The scan <code>.dat</code> could not be parsed as a 2D grid (not a clean N₁×N₂ surface).
        </div>
      </div>
    );
  }

  const expected = grid.axis1.length * grid.axis2.length;
  // COUNT-ASSERT (identity seam): every node must have a geometry, else the handoff is disabled.
  const complete = surface.geometries.length === expected;

  // ΔE (kcal/mol) relative to the global minimum — the colour; the reference is a labelled choice.
  const emin = Math.min(...grid.energies.flat());
  const z = grid.energies.map((row) => row.map((e) => (e - emin) * HARTREE_TO_KCAL));
  const annotations = cornerAnnotations(grid.axis1, grid.axis2);

  const refine = async (i1: number, i2: number) => {
    if (refining || !complete) return;
    setRefining(true);
    setRefineError(null);
    try {
      // The node's seed and the frame it is (ADR-031 §4): `geometries[row − 1]`, `{scan, k: row − 1}`.
      const { row, seed, sourceFrame } = surfaceNodeSeed(grid, surface.geometries, i1, i2);
      if (!seed) throw new Error(`no geometry for node (${i1}, ${i2}) → row ${row}`);
      // The shared refine (ADR-024 o27.4.3), as the 1D profile's: the target read at the click, THIS
      // job's own input (method/charge), the picked node as the seed, fitted, created, grouped and
      // opened with auto-run on that target. `methodOverride` `{}` = inherit (byte-identical).
      setRefineError(
        await runOptTsRefine({
          readTarget: runOn.read,
          sourceJobId: jobId,
          title: `OptTS — ${jobTitle}`,
          seed,
          sourceFrame,
          options: methodOverride,
          getJob: (id) => invoke<Job>("get_job", { id }),
          create: (input, frame) =>
            createOptTsJob({ sourceJobId: jobId, sourceFrame: frame, title: `OptTS — ${jobTitle}`, inputContent: input }),
          deps: tauriFanoutDeps((id) => picker.assignPicked(id)),
          openAndRun: onOpenAndRun,
        }),
      );
    } catch (e) {
      // Only the node lookup throws here, before anything is read or created.
      console.error("[optts-2d]", e);
      setRefineError(`${String(e)} — no job was created`);
    } finally {
      setRefining(false);
    }
  };

  return (
    <div className="scan-surface-panel">
      <div className="scan-head">
        2D relaxed surface scan
        <span className="muted">
          {" "}· {grid.axis1.length} × {grid.axis2.length} = {expected} points
        </span>
      </div>

      {!complete ? (
        <div className="banner warn">
          Incomplete scan: {surface.geometries.length} of {expected} point geometries present.
          Click-to-refine is disabled until the run finishes (never hand OptTS a wrong node).
        </div>
      ) : (
        <div className="muted scan-surface-hint">
          Click a grid node to refine THAT geometry with OptTS. The global maximum is a stepwise
          corner, not the transition state — pick the col yourself (no auto-selection). The
          refined job {runsOnText(runOn.read())}.
        </div>
      )}

      {refineError ? (
        <div className="banner err">OptTS refine: {refineError}</div>
      ) : null}

      <div className="scan-surface-grouprow">
        <FanoutRunOn choice={runOn} disabled={refining} />
      </div>

      <div className="scan-surface-grouprow">
        <span className="muted">refined child group:</span>
        <GroupPicker
          compact
          groups={picker.groups}
          value={picker.pickedGroupId}
          onChange={picker.onChange}
          sourceGroupId={picker.sourceGroupId}
          recent={picker.recent}
          projectRootId={picker.projectRootId}
          onCreateSubgroup={picker.onCreateSubgroup}
          aria-label="Destination group for the refined child"
        />
      </div>

      {/* OptTS method for the clicked-node refine — default "Inherit from source" (byte-identical);
          pick a level to refine at (fixes XTB scan → XTB OptTS). */}
      <OptTSMethodPicker sourceIsXtb={sourceIsXtb} onChange={setMethodOverride} />

      <ContourPlot
        axis1={grid.axis1}
        axis2={grid.axis2}
        z={z}
        x1Label="coordinate 1 (Å)"
        x2Label="coordinate 2 (Å)"
        colorbarTitle="ΔE (kcal/mol)"
        annotations={annotations}
        nodeLabel={(i1, i2) => scanPointLabel(grid.nodeRow(i1, i2) - 1)}
        onNodeClick={(i1, i2) => refine(i1, i2)}
      />
    </div>
  );
}

/** Label the four grid corners by bond length (facts) with a light reactant/product hint —
 * orientation only, never a TS claim. Long/short is per-axis, so it is correct whether the scan
 * steps low→high or high→low. */
function cornerAnnotations(
  axis1: number[],
  axis2: number[],
): Array<{ i1: number; i2: number; text: string }> {
  const last1 = axis1.length - 1;
  const last2 = axis2.length - 1;
  const a1max = Math.max(axis1[0], axis1[last1]);
  const a2max = Math.max(axis2[0], axis2[last2]);
  const label = (c1: number, c2: number): string => {
    const long1 = c1 === a1max;
    const long2 = c2 === a2max;
    if (long1 && long2) return "reactant (both long)";
    if (!long1 && !long2) return "product (both short)";
    return "stepwise (1 long, 1 short)";
  };
  const corners: Array<[number, number]> = [
    [0, 0],
    [0, last2],
    [last1, 0],
    [last1, last2],
  ];
  return corners.map(([i1, i2]) => ({ i1, i2, text: label(axis1[i1], axis2[i2]) }));
}
