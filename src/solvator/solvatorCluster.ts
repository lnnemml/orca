//! A SOLVATOR job's solvated cluster on the job page (W1-S) — DISPLAY only: not a result, not a
//! source for another job (that fork is ADR-029's). Pure and React-free: the gate, the two-fragment
//! preview Scene, the header line and the Save-.xyz text. The cluster itself is read and verified in
//! Rust (`read_solvator_cluster`, `src-tauri/src/parse/solvator.rs`); nothing here re-checks units.

import type { SolvatorCluster } from "../types";
import type { Scene, SceneFragment } from "../scene/types";
import { stampFreshIds } from "../scene/ids";
import { mergeToXyz } from "../scene/scene";

/**
 * Whether a job input requests ORCA's SOLVATOR — a `%solvator` block (any case), outside a `#`
 * comment; the word right after `%` must be exactly `solvator`. The TS twin of Rust's
 * `results::input_has_solvator`, pinned to it by ONE shared case table
 * (`src-tauri/tests/fixtures/input_has_solvator_cases.json`, read by both test suites).
 */
export function inputHasSolvator(content: string): boolean {
  return content.split("\n").some((line) => {
    const code = line.split("#")[0];
    return code
      .split("%")
      .slice(1)
      .some((after) => (/^[A-Za-z0-9]*/.exec(after)?.[0] ?? "").toLowerCase() === "solvator");
  });
}

/** The file the cluster was read from, by name (the header and the .xyz comment line say it). */
export function clusterSourceFile(cluster: SolvatorCluster): string {
  return cluster.source === "solvator_xyz" ? "input.solvator.xyz" : "input.property.txt";
}

/** A solute displacement above this is called out in the header as "solute moved". */
export const SOLUTE_MOVED_THRESHOLD_ANGSTROM = 0.05;

/**
 * The preview Scene: fragment 0 = the solute rows `0..solute_atoms` (drawn in CPK colours),
 * fragment 1 = the solvent rows (one flat palette colour — `MoleculeViewer` styles fragments 1+ that
 * way), so the two read apart with no viewer change. Fresh 0-based ids (preview-only, like the GOAT
 * conformer preview). No solvent fragment when there is no solvent.
 */
export function clusterScene(cluster: SolvatorCluster): Scene {
  const raw = cluster.elements.map((element, i) => {
    const [x, y, z] = cluster.xyz_angstrom[i];
    return { element, x, y, z };
  });
  const solute = stampFreshIds(raw.slice(0, cluster.solute_atoms), 0);
  const fragments: SceneFragment[] = [
    { id: "solvator-solute", name: "solute", atoms: solute.atoms, charge: 0, source: "import" },
  ];
  let nextAtomId = solute.nextAtomId;
  if (cluster.solvent_atoms > 0) {
    const solvent = stampFreshIds(raw.slice(cluster.solute_atoms), nextAtomId);
    fragments.push({ id: "solvator-solvent", name: "solvent", atoms: solvent.atoms, charge: 0, source: "import" });
    nextAtomId = solvent.nextAtomId;
  }
  return { fragments, multiplicity: 1, nextAtomId };
}

/** The header: counts, the source file and the solute displacement (3 decimals). `moved` is true
 * above {@link SOLUTE_MOVED_THRESHOLD_ANGSTROM} — the panel shows that part emphasised. */
export function clusterHeader(cluster: SolvatorCluster): { counts: string; delta: string; moved: boolean } {
  const total = cluster.solute_atoms + cluster.solvent_atoms;
  const moved = cluster.solute_max_delta_angstrom > SOLUTE_MOVED_THRESHOLD_ANGSTROM;
  const d = cluster.solute_max_delta_angstrom.toFixed(3);
  return {
    counts: `${total} atoms — solute ${cluster.solute_atoms} + solvent ${cluster.solvent_atoms} · from ${clusterSourceFile(cluster)}`,
    delta: moved ? `solute moved max Δ ${d} Å` : `solute max Δ ${d} Å`,
    moved,
  };
}

/** The Save-.xyz text: xmol, the shared canonical row format (`mergeToXyz`), the comment line naming
 * the job id and the source file. */
export function clusterXyzText(cluster: SolvatorCluster, jobId: string): string {
  return mergeToXyz(
    clusterScene(cluster),
    `SOLVATOR cluster of job ${jobId} from ${clusterSourceFile(cluster)}` +
      ` (solute ${cluster.solute_atoms} + solvent ${cluster.solvent_atoms} atoms)`,
  );
}
