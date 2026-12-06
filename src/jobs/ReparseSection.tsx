/**
 * Settings → "Results parser" (W1-P Part B): re-parse existing jobs with the current parser, on
 * Anton's trigger only — nothing runs on mount or at startup. Step 1 "Check" is the read-only dry
 * run (`list_stale_parse_jobs`): the count and the list. Step 2 "Re-parse" (`reparse_stale_jobs`)
 * runs job by job and shows the per-result counts and every job that did not end cleanly. A parsed
 * job whose re-parse now fails keeps its previous results (never downgraded) and is listed. While it
 * runs, the only event is `reparse:progress` (k of N); the run emits no per-job `job:status` (that
 * froze the window at the live gate), and the backend refuses a second run while one runs.
 */
import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type { ReparseOutcome, ReparseProgress, StaleScan } from "../types";
import {
  REPARSE_PROGRESS_EVENT,
  outcomeLine,
  outcomeSummary,
  outcomesNeedingAttention,
  progressLine,
  staleSummary,
} from "./reparse";

export function ReparseSection() {
  const [scan, setScan] = useState<StaleScan | null>(null);
  const [outcomes, setOutcomes] = useState<ReparseOutcome[] | null>(null);
  const [busy, setBusy] = useState<"check" | "run" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [progress, setProgress] = useState<ReparseProgress | null>(null);
  /** The check's count, kept to name it beside the run's own total when they differ. */
  const [listed, setListed] = useState<number | undefined>(undefined);

  const check = async () => {
    setBusy("check");
    setError(null);
    setOutcomes(null);
    try {
      setScan(await invoke<StaleScan>("list_stale_parse_jobs"));
    } catch (e) {
      setScan(null);
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const run = async () => {
    setBusy("run");
    setError(null);
    setProgress(null);
    setListed(scan?.jobs.length);
    let unlisten: UnlistenFn | null = null;
    try {
      // Listen BEFORE invoking so the first job's progress is not missed; dropped when the run ends.
      // Inside the `try`: a rejected `listen` lands in the error banner and still clears `busy`. The
      // handler only sets local state — no IPC (the run emits ~1 event per job; live gate 2026-12-05).
      unlisten = await listen<ReparseProgress>(REPARSE_PROGRESS_EVENT, (e) => setProgress(e.payload));
      setOutcomes(await invoke<ReparseOutcome[]>("reparse_stale_jobs"));
      setScan(null); // the list is stale now; "Check" again re-reads it
    } catch (e) {
      setError(String(e)); // incl. the backend's "a bulk re-parse is already running"
    } finally {
      unlisten?.();
      setProgress(null);
      setBusy(null);
    }
  };

  const attention = outcomes ? outcomesNeedingAttention(outcomes) : [];

  return (
    <div className="card" style={{ marginTop: 12 }}>
      <div className="label">Results parser</div>
      <div style={{ fontSize: 12, color: "var(--muted)", marginBottom: 6 }}>
        Re-derive the stored results of finished jobs with the current parser. A parsed job whose
        re-parse fails keeps its previous results.
      </div>
      <div className="row">
        <button className="btn" onClick={check} disabled={busy !== null}>
          {busy === "check" ? "Checking…" : "Check for stale results"}
        </button>
        {scan && scan.jobs.length > 0 ? (
          <button className="btn btn-primary" onClick={run} disabled={busy !== null}>
            {busy === "run" ? "Re-parsing…" : `Re-parse ${scan.jobs.length} job${scan.jobs.length === 1 ? "" : "s"}`}
          </button>
        ) : null}
      </div>

      {busy === "run" && progress ? (
        <div className="mono" style={{ fontSize: 12, marginTop: 6 }}>
          {progressLine(progress)}
        </div>
      ) : null}

      {scan ? (
        <div style={{ fontSize: 12, marginTop: 6 }}>
          {staleSummary(scan)}
          {scan.jobs.length > 0 ? (
            <details style={{ marginTop: 4 }}>
              <summary>Jobs</summary>
              <ul className="mono" style={{ margin: "4px 0", paddingLeft: 18 }}>
                {scan.jobs.map((j) => (
                  <li key={j.job_id}>
                    {j.title} ({j.status},{" "}
                    {j.reason === "old_parser_version" ? `parser v${j.stored_parser_version ?? "?"}` : "parse failed"}
                    {j.dir_present ? "" : ", no job directory"})
                  </li>
                ))}
              </ul>
            </details>
          ) : null}
        </div>
      ) : null}

      {outcomes ? (
        <div style={{ fontSize: 12, marginTop: 6 }}>
          <div style={{ color: attention.length ? "var(--warn)" : "var(--ok)" }}>{outcomeSummary(outcomes, listed)}</div>
          {attention.length ? (
            <ul className="mono" style={{ margin: "4px 0", paddingLeft: 18, whiteSpace: "pre-wrap" }}>
              {attention.map((o) => (
                <li key={o.job_id}>{outcomeLine(o)}</li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : null}

      {error ? (
        <div className="banner err" style={{ marginTop: 6 }}>
          {error}
        </div>
      ) : null}
    </div>
  );
}
