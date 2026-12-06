import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import type { SolvatorCluster } from "../types";
import { MoleculeViewer } from "../viewer/MoleculeViewer";
import { isTerminalSuccessStatus } from "../scene/ensemble";
import { exportName, saveText } from "../export/save";
import { clusterHeader, clusterScene, clusterXyzText, inputHasSolvator } from "./solvatorCluster";

/**
 * A SOLVATOR job's solvated cluster (W1-S) — DISPLAY only, shown beside the GOAT ensemble panel.
 * Gated on the INPUT (a `%solvator` block — a SOLVATOR job is routed past the results parse and has
 * no results row) and on a terminal-success status; only then is `read_solvator_cluster` invoked,
 * once. `null` (no cluster file) hides the panel; a refused cluster (a named post-condition error
 * from the Rust reader) shows an error banner with the message. Solute in CPK colours, solvent in
 * one flat colour (a two-fragment preview Scene).
 */
export function SolvatorClusterPanel({
  jobId,
  jobTitle,
  inputContent,
  status,
}: {
  jobId: string;
  jobTitle: string;
  inputContent: string;
  status: string;
}) {
  const gated = inputHasSolvator(inputContent) && isTerminalSuccessStatus(status);
  // undefined = not loaded (or gated off); null = no cluster file; else the cluster.
  const [cluster, setCluster] = useState<SolvatorCluster | null | undefined>(undefined);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);

  useEffect(() => {
    if (!gated) return;
    let live = true;
    setLoadError(null);
    invoke<SolvatorCluster | null>("read_solvator_cluster", { id: jobId })
      .then((c) => {
        if (live) setCluster(c);
      })
      .catch((e: unknown) => {
        if (live) setLoadError(String(e));
      });
    return () => {
      live = false;
    };
  }, [gated, jobId]);

  const scene = useMemo(() => (cluster ? clusterScene(cluster) : null), [cluster]);

  if (!gated) return null;
  if (loadError) {
    return (
      <div className="banner err" style={{ marginBottom: 10, whiteSpace: "pre-wrap" }}>
        The solvated cluster of this SOLVATOR job could not be shown: {loadError}
      </div>
    );
  }
  if (!cluster || !scene) return null;

  const header = clusterHeader(cluster);
  const saveXyz = async () => {
    setSaveError(null);
    try {
      await saveText(exportName(jobTitle, "solvated-cluster", "xyz"), clusterXyzText(cluster, jobId), "xyz");
    } catch (e) {
      setSaveError(String(e));
    }
  };

  return (
    <div className="ensemble-panel" data-testid="solvator-cluster-panel">
      <div className="ensemble-head">
        <span className="section-title">Solvated cluster</span>
        <button className="btn btn-sm" onClick={saveXyz}>
          Save .xyz
        </button>
      </div>
      <div className="muted" style={{ fontSize: 12, marginBottom: 6 }}>
        {header.counts} ·{" "}
        {header.moved ? <strong data-testid="solute-moved">{header.delta}</strong> : <span>{header.delta}</span>}
      </div>
      <div className="viewer-panel" style={{ height: 420 }}>
        <MoleculeViewer scene={scene} />
      </div>
      <div className="muted" style={{ fontSize: 12, marginTop: 6 }}>
        Solute in element colours, solvent in one colour. Display only — the cluster is not stored as a
        result of this job.
      </div>
      {saveError ? (
        <div className="banner err" style={{ marginTop: 6 }}>
          Save failed: {saveError}
        </div>
      ) : null}
    </div>
  );
}
