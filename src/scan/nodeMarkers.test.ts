import { describe, expect, it } from "vitest";

import { scanPointLabel } from "../jobs/lineage-ref";
import { contourHoverTemplate, gridTraces, nodeHoverTemplate, nodeMarkers } from "./nodeMarkers";
import { parseScanSurface2d } from "./scanSurface2d";
import { DIELS_ALDER_10X10_ACT } from "./scanSurface2d.fixture";

describe("the 2D node markers carry 'точка N' (ADR-031 §8, L4 Part B)", () => {
  const grid = parseScanSurface2d(DIELS_ALDER_10X10_ACT)!;
  const label = (i1: number, i2: number) => scanPointLabel(grid.nodeRow(i1, i2) - 1);
  // ΔE (kcal/mol) against the global minimum, as the panel computes it for the contour.
  const emin = Math.min(...grid.energies.flat());
  const z = grid.energies.map((row) => row.map((e) => (e - emin) * 627.509474));

  // The number is the point-file / `.dat` row, the same one a derived job's card names for
  // `job:<id>/scan:<N-1>`. CONTROL (`ctl:node_label`): label with `nodeRow` unshifted (`scanPointLabel(row)`)
  // or by 0-based flat index → red.
  it("marker m is node (⌊m/N₂⌋, m mod N₂), labelled with its point-file number m+1", () => {
    const m = nodeMarkers(grid.axis1, grid.axis2, z, label);
    expect(m.x).toHaveLength(100);
    expect(m.customdata[0][0]).toBe("точка 1"); // reactant → input.1.xyz
    expect(m.customdata[9][0]).toBe("точка 10"); // (3.446, 1.50) stepwise → input.10.xyz — `[ctl:node_label]`
    expect(m.customdata[90][0]).toBe("точка 91"); // (1.50, 3.446) stepwise → input.91.xyz
    expect(m.customdata[99][0]).toBe("точка 100"); // product → input.100.xyz
    // Marker 9: the X axis is coordinate 2, the Y axis coordinate 1.
    expect([m.x[9], m.y[9]]).toEqual([grid.axis2[9], grid.axis1[0]]);
    expect([m.x[90], m.y[90]]).toEqual([grid.axis2[0], grid.axis1[9]]);
    // Every marker agrees with the grid's own nodeRow.
    for (let i1 = 0; i1 < 10; i1++) for (let i2 = 0; i2 < 10; i2++) expect(m.customdata[i1 * 10 + i2][0]).toBe(`точка ${grid.nodeRow(i1, i2)}`);
  });

  it("the card's scan label and the tooltip are one function", () => {
    expect(scanPointLabel(11)).toBe("точка 12");
  });

  // The hover shows the label first, then the node's ΔE (the contour's own line, same unit and format),
  // then the coordinates. CONTROL (`ctl:hover_template`): drop `%{customdata[0]}` or the ΔE line → red.
  it("the marker hover template reads: label, ΔE, coordinates", () => {
    expect(nodeHoverTemplate("coordinate 1 (Å)", "coordinate 2 (Å)")).toBe(
      "%{customdata[0]}<br>ΔE: %{customdata[1]:.2f} kcal/mol<br>coordinate 2 (Å): %{x:.3f}<br>coordinate 1 (Å): %{y:.3f}<extra></extra>",
    );
  });

  // The MED of the L4 verifier: a marker wins plotly's `closest` hover near a node, so its hover must
  // carry the ΔE the contour would have shown there. jsdom sees the trace DATA only; what plotly draws is
  // Anton's live gate. CONTROL (`ctl:node_energy`): drop ΔE from the marker's `customdata` (or put the
  // wrong cell) → red.
  it("every node's hover carries its ΔE (the grid's value at that node); the contour's hover is unchanged", () => {
    const [contour, markersTrace] = gridTraces({
      axis1: grid.axis1,
      axis2: grid.axis2,
      z,
      x1Label: "coordinate 1 (Å)",
      x2Label: "coordinate 2 (Å)",
      colorbarTitle: "ΔE (kcal/mol)",
      nodeLabel: label,
    });
    const markers = markersTrace as typeof markersTrace & { customdata: [string, number][] }; // the 2nd trace is the scatter
    // The contour's template is byte-for-byte what it was before the markers had a hover.
    expect(contour.hovertemplate).toBe(
      "coordinate 2 (Å): %{x:.3f}<br>coordinate 1 (Å): %{y:.3f}<br>ΔE: %{z:.2f} kcal/mol<extra></extra>",
    );
    expect(contour.hovertemplate).toBe(contourHoverTemplate("coordinate 1 (Å)", "coordinate 2 (Å)"));
    expect(contour.z).toBe(z);
    // The marker repeats the contour's ΔE line, with the node's own value.
    expect(markers.hovertemplate).toContain("ΔE: %{customdata[1]:.2f} kcal/mol"); // [ctl:node_energy]
    expect(markers.customdata).toHaveLength(100);
    for (let i1 = 0; i1 < 10; i1++) {
      for (let i2 = 0; i2 < 10; i2++) {
        const [text, dE] = markers.customdata[i1 * 10 + i2];
        expect(dE, `${text} ΔE`).toBe(z[i1][i2]); // [ctl:node_energy]
        expect(text).toBe(`точка ${grid.nodeRow(i1, i2)}`);
      }
    }
    // The reactant corner is the grid's own zero-referenced value, the product the global minimum (0).
    expect(markers.customdata[99][1]).toBe(0);
    expect(markers.customdata[0][1]).toBeGreaterThan(0);
  });
});
