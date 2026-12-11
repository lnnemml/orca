/**
 * The 2D surface's plotly traces as plain data (ADR-031 §8, L4 Part B) — kept out of
 * `ContourPlot.tsx`, the one file that imports plotly, so they are testable. (jsdom checks the trace
 * **data** only; what plotly draws on hover is Anton's live gate.)
 *
 * Markers are in **row-major order** (coordinate 1 outer, coordinate 2 inner), the same order as
 * `grid.nodeRow`: marker `m` is node `(⌊m / N₂⌋, m mod N₂)`. A marker's hover is
 * `точка N · ΔE · coordinates`: `label(i1, i2)` — the panel passes `scanPointLabel(grid.nodeRow(i1, i2)
 * − 1)`, "точка N" with `N` the point-file / `.dat` row number, the number a derived job's card names —
 * and the node's own ΔE.
 *
 * **Why the marker carries ΔE.** Plotly's `closest` hover keeps only the nearest point, and a marker
 * near the cursor wins over the contour there. A marker hover without ΔE would hide the contour's
 * "ΔE: … kcal/mol" at exactly the data points, so the marker repeats it — the same value, unit and
 * format as the contour's ({@link energyLine}).
 */

/** The hover line of ΔE, from a plotly value reference (`%{z}` on the contour, `%{customdata[1]}` on a marker). */
function energyLine(ref: string): string {
  return `ΔE: %{${ref}:.2f} kcal/mol`;
}

/** The contour trace's hover template (unchanged by the node markers). */
export function contourHoverTemplate(x1Label: string, x2Label: string): string {
  return `${x2Label}: %{x:.3f}<br>${x1Label}: %{y:.3f}<br>${energyLine("z")}<extra></extra>`;
}

/**
 * A node marker's hover template: the point label, the node's ΔE (the contour's line, same format),
 * then the node's coordinates (the X axis is coordinate 2, the Y axis coordinate 1). `customdata[m]`
 * is `[label, ΔE]`.
 */
export function nodeHoverTemplate(x1Label: string, x2Label: string): string {
  return `%{customdata[0]}<br>${energyLine("customdata[1]")}<br>${x2Label}: %{x:.3f}<br>${x1Label}: %{y:.3f}<extra></extra>`;
}

export interface NodeMarkers {
  x: number[];
  y: number[];
  /** `[label, ΔE]` of each marker, index-aligned with `x` / `y`. */
  customdata: [string, number][];
}

/** The markers of an `N₁ × N₂` grid; `z[i1][i2]` is the ΔE (kcal/mol) at node `(i1, i2)`. */
export function nodeMarkers(axis1: number[], axis2: number[], z: number[][], label: (i1: number, i2: number) => string): NodeMarkers {
  const out: NodeMarkers = { x: [], y: [], customdata: [] };
  for (let i1 = 0; i1 < axis1.length; i1++) {
    for (let i2 = 0; i2 < axis2.length; i2++) {
      out.x.push(axis2[i2]);
      out.y.push(axis1[i1]);
      out.customdata.push([label(i1, i2), z[i1][i2]]);
    }
  }
  return out;
}

export interface GridTracesInput {
  axis1: number[];
  axis2: number[];
  /** `z[i1][i2]` — ΔE (kcal/mol) at `(axis1[i1], axis2[i2])`. */
  z: number[][];
  x1Label: string;
  x2Label: string;
  colorbarTitle: string;
  nodeLabel: (i1: number, i2: number) => string;
}

/** The two traces `ContourPlot` draws: the filled contour, then the clickable node markers. */
export function gridTraces(g: GridTracesInput) {
  const markers = nodeMarkers(g.axis1, g.axis2, g.z, g.nodeLabel);
  return [
    {
      type: "contour" as const,
      x: g.axis2,
      y: g.axis1,
      z: g.z,
      colorscale: "Viridis",
      contours: { coloring: "heatmap" as const },
      colorbar: { title: { text: g.colorbarTitle }, thickness: 12 },
      hovertemplate: contourHoverTemplate(g.x1Label, g.x2Label),
    },
    {
      type: "scatter" as const,
      mode: "markers" as const,
      x: markers.x,
      y: markers.y,
      customdata: markers.customdata,
      marker: { size: 6, color: "rgba(255,255,255,0.35)", line: { width: 0 } },
      hovertemplate: nodeHoverTemplate(g.x1Label, g.x2Label),
      showlegend: false,
    },
  ];
}
