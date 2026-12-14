/**
 * The "For SI…" dialog (ADR-021 B12 amendment, Part B): export a group for a paper's SI with stable
 * codes. It loads `si_export_plan`; per top-level unit it shows the counts and — only for a unit with
 * an uncoded job — a prefix field pre-filled with the proposal, upper-cased as typed and checked by
 * `si_check_prefix` (debounced; the export's own rule), with a tick per new numbering. The equal-
 * prefix warning only warns (P3). Stale results: "Re-parse first" (the existing bulk re-parse,
 * Export disabled while it runs, the plan reloaded after) or "Export anyway". "Import codes from
 * INDEX.csv…" runs the dry run, shows its report, asks before writing reserved rows, then imports.
 * Every refusal the backend returns is shown verbatim, and the plan is reloaded after it.
 *
 * The logic is `si-dialog.ts` (pure, tested); the run lives in the `si-run` store, so closing the
 * dialog does not cancel it and reopening shows it as busy. Rendering is Anton's live gate.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type { Group, ReparseOutcome, ReparseProgress, SiPlan, SiSeedReport } from "../types";
import { REPARSE_PROGRESS_EVENT, outcomeSummary, progressLine } from "../jobs/reparse";
import { exportGroupSi, importSiCodes, pickExportFolder, pickIndexCsv, siCheckPrefix, siExportPlan } from "./save";
import {
  type CheckState,
  ROOT_HINT,
  currentCheck,
  editableUnits,
  exportArgs,
  exportGate,
  exportResultText,
  importGate,
  initialPrefixes,
  needsReservedConfirmation,
  newNumberingText,
  newPrefixesNeeded,
  proposalReasonText,
  seedReportLines,
  sharedPrefixWarnings,
  unitCountsText,
  upperCasePrefix,
} from "./si-dialog";
import { runSi, runningText, useSiRun } from "./si-run";

/** How long a typed prefix rests before it is checked. */
export const CHECK_DEBOUNCE_MS = 300;

interface SiExportDialogProps {
  group: Group;
  /** The group is a project root (no parent): no "export the project root" hint. */
  isRoot: boolean;
  onClose: () => void;
}

/** The dry run of a code import, waiting for the real run. */
interface PendingSeed {
  path: string;
  dry: SiSeedReport;
  reservedConfirmed: boolean;
}

export function SiExportDialog({ group, isRoot, onClose }: SiExportDialogProps) {
  const running = useSiRun((s) => s.running);
  const last = useSiRun((s) => s.last);
  const [plan, setPlan] = useState<SiPlan | null>(null);
  const [planError, setPlanError] = useState<string | null>(null);
  const [text, setText] = useState<Record<string, string>>({});
  const [checks, setChecks] = useState<Record<string, CheckState | undefined>>({});
  const [ticked, setTicked] = useState<Set<string>>(new Set());
  const [allowStale, setAllowStale] = useState(false);
  const [seed, setSeed] = useState<PendingSeed | null>(null);
  const [progress, setProgress] = useState<ReparseProgress | null>(null);
  const [reparseSummary, setReparseSummary] = useState<string | null>(null);

  // The latest text per unit: an answer for older text is dropped.
  const latest = useRef<Record<string, string>>({});
  const timers = useRef<Record<string, ReturnType<typeof setTimeout>>>({});

  useEffect(() => {
    useSiRun.getState().dialogOpened();
    const pending = timers.current;
    return () => {
      Object.values(pending).forEach(clearTimeout);
      useSiRun.getState().dialogClosed();
    };
  }, []);

  const scheduleCheck = useCallback(
    (unitId: string, typed: string, delay: number) => {
      latest.current[unitId] = typed;
      clearTimeout(timers.current[unitId]);
      if (typed === "") {
        setChecks((c) => ({ ...c, [unitId]: undefined }));
        return;
      }
      setChecks((c) => ({ ...c, [unitId]: { state: "checking", typed } }));
      timers.current[unitId] = setTimeout(() => {
        siCheckPrefix(group.id, unitId, typed).then(
          (check) => {
            if (latest.current[unitId] === typed) setChecks((c) => ({ ...c, [unitId]: { state: "done", check } }));
          },
          (e) => {
            if (latest.current[unitId] === typed) setChecks((c) => ({ ...c, [unitId]: { state: "error", typed, message: String(e) } }));
          },
        );
      }, delay);
    },
    [group.id],
  );

  /** (Re)load the plan; a field the user already filled keeps its text, and every field is checked
   *  again against the state the plan was read from. */
  const reload = useCallback(async () => {
    try {
      const next = await siExportPlan(group.id);
      setPlanError(null);
      setPlan(next);
      const fresh = initialPrefixes(next);
      const kept: Record<string, string> = {};
      for (const u of editableUnits(next)) kept[u.unit_id] = latest.current[u.unit_id] ?? fresh[u.unit_id];
      latest.current = { ...kept };
      setText(kept);
      setChecks({});
      for (const [unitId, typed] of Object.entries(kept)) scheduleCheck(unitId, typed, 0);
    } catch (e) {
      setPlanError(String(e));
    }
  }, [group.id, scheduleCheck]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const form = { text, checks, ticked, allowStale };
  const busy = running !== null && running.kind !== "reparse";
  const reparsing = running?.kind === "reparse";
  const outcome = last && last.groupId === group.id ? last : null;

  const edit = (unitId: string, raw: string) => {
    const typed = upperCasePrefix(raw);
    setText((t) => ({ ...t, [unitId]: typed }));
    scheduleCheck(unitId, typed, CHECK_DEBOUNCE_MS);
  };

  const toggleTick = (prefix: string) =>
    setTicked((prev) => {
      const next = new Set(prev);
      if (next.has(prefix)) next.delete(prefix);
      else next.add(prefix);
      return next;
    });

  const runExport = async () => {
    if (!plan) return;
    const dest = await pickExportFolder();
    if (!dest) return;
    const { prefixes, newPrefixes } = exportArgs(plan, form);
    useSiRun.getState().clearLast();
    try {
      await runSi("export", group.id, () => exportGroupSi({ groupId: group.id, destParent: dest, prefixes, newPrefixes, allowStale }), exportResultText);
    } catch {
      // The refusal is recorded verbatim as `last` (runSi) and shown below.
    }
    await reload();
  };

  const reparse = async () => {
    setReparseSummary(null);
    let unlisten: UnlistenFn | null = null;
    useSiRun.getState().clearLast();
    try {
      unlisten = await listen<ReparseProgress>(REPARSE_PROGRESS_EVENT, (e) => setProgress(e.payload));
      const outcomes = await runSi("reparse", group.id, () => invoke<ReparseOutcome[]>("reparse_stale_jobs"));
      setReparseSummary(outcomeSummary(outcomes));
    } catch {
      // The backend's refusal (e.g. "a bulk re-parse is already running") is `last`, shown below.
    } finally {
      unlisten?.();
      setProgress(null);
    }
    await reload();
  };

  const importDryRun = async () => {
    const path = await pickIndexCsv();
    if (!path) return;
    useSiRun.getState().clearLast();
    setSeed(null);
    try {
      const dry = await runSi("import", group.id, () => importSiCodes(path, true));
      setSeed({ path, dry, reservedConfirmed: false });
    } catch {
      // Shown verbatim (`last`).
    }
  };

  const importForReal = async () => {
    if (!seed || !importGate(seed.dry, seed.reservedConfirmed, running !== null)) return;
    useSiRun.getState().clearLast();
    try {
      await runSi("import", group.id, () => importSiCodes(seed.path, false), (r) => `Codes imported: ${seedReportLines(r, false).join(" ")}`);
      setSeed(null);
    } catch {
      // Shown verbatim (`last`).
    }
    await reload();
  };

  const gate = plan ? exportGate(plan, form, { busy, reparsing }) : { enabled: false, reasons: ["loading the plan…"] };
  const warnings = plan ? sharedPrefixWarnings(plan, form) : [];
  const newNeeded = plan ? newPrefixesNeeded(plan, form) : [];

  return (
    <div className="si-dialog-backdrop">
      <div className="si-dialog" role="dialog" aria-label={`Export “${group.name}” for SI`}>
        <div className="si-dialog-head">
          <span className="label">For SI — “{group.name}”</span>
          <button className="icon-btn" title="Close (a running export continues)" onClick={onClose}>
            ✕
          </button>
        </div>

        {!isRoot ? <div className="si-hint muted">{ROOT_HINT}: the first SI export of a job fixes its code.</div> : null}
        {running ? (
          <div className="si-busy" role="status">
            {runningText(running.kind)}
            {progress ? ` ${progressLine(progress)}` : ""}
          </div>
        ) : null}
        {planError ? (
          <div className="si-error" role="alert">
            {planError}
          </div>
        ) : null}

        {plan ? (
          <>
            <table className="si-units">
              <tbody>
                {plan.units.map((u) => {
                  const editable = u.uncoded > 0;
                  const check = currentCheck(form, u.unit_id);
                  const state = form.checks[u.unit_id];
                  return (
                    <tr key={u.unit_id}>
                      <td>
                        <div>{u.unit_id === plan.group_id ? `${u.name} (its own jobs)` : u.name}</div>
                        <div className="muted si-small">{unitCountsText(u)}</div>
                      </td>
                      <td>
                        {editable ? (
                          <>
                            <input
                              className="input si-prefix"
                              aria-label={`Prefix for “${u.name}”`}
                              value={text[u.unit_id] ?? ""}
                              maxLength={16}
                              spellCheck={false}
                              onChange={(e) => edit(u.unit_id, e.currentTarget.value)}
                            />
                            <div className="muted si-small">{proposalReasonText(u.reason)}</div>
                            <div className="si-small" data-testid={`check-${u.unit_id}`}>
                              {state?.state === "checking"
                                ? "checking…"
                                : state?.state === "error"
                                  ? `the check failed: ${state.message}`
                                  : check
                                    ? check.allowed
                                      ? `allowed${check.new ? " — a new numbering" : ""}`
                                      : `${check.refusal ?? "not allowed"}${
                                          check.holder
                                            ? ` (held by ${check.holder.code}, ${check.holder.group_path.join(" / ") || "no group"})`
                                            : ""
                                        }`
                                    : ""}
                            </div>
                          </>
                        ) : (
                          <span className="muted si-small">every job coded — no prefix needed</span>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>

            {newNeeded.map((p) => (
              <label key={p} className="si-tick">
                <input type="checkbox" checked={ticked.has(p)} onChange={() => toggleTick(p)} /> {newNumberingText(p)}
              </label>
            ))}

            {warnings.map((w) => (
              <div key={w} className="si-warning" role="note">
                {w}
              </div>
            ))}

            {plan.stale.length > 0 ? (
              <div className="si-stale">
                <div>
                  {plan.stale.length} job(s) have results from an older parser (or a failed parse), so whether their
                  geometry belongs in SI_geometries cannot be assessed:{" "}
                  {plan.stale.map((s) => s.code ?? s.title).join(", ")}.
                </div>
                <div className="row">
                  <button className="btn btn-sm" onClick={reparse} disabled={running !== null}>
                    Re-parse first
                  </button>
                  <span className="muted si-small">(re-parses every stale job of the database)</span>
                  <label className="si-tick">
                    <input type="checkbox" checked={allowStale} onChange={() => setAllowStale(!allowStale)} /> Export anyway
                  </label>
                </div>
                {reparseSummary ? <div className="si-small">{reparseSummary}</div> : null}
              </div>
            ) : reparseSummary ? (
              <div className="si-small">{reparseSummary}</div>
            ) : null}

            {seed ? (
              <div className="si-seed">
                <div className="label">Import codes from {seed.path} — dry run</div>
                {seedReportLines(seed.dry, true).map((l) => (
                  <div key={l} className="si-small">
                    {l}
                  </div>
                ))}
                {needsReservedConfirmation(seed.dry) ? (
                  <label className="si-tick">
                    <input
                      type="checkbox"
                      checked={seed.reservedConfirmed}
                      onChange={() => setSeed({ ...seed, reservedConfirmed: !seed.reservedConfirmed })}
                    />{" "}
                    Store the {seed.dry.reserved_missing_jobs.length} reserved row(s): these rows are permanent
                  </label>
                ) : null}
                <div className="row">
                  <button
                    className="btn btn-sm"
                    onClick={importForReal}
                    disabled={!importGate(seed.dry, seed.reservedConfirmed, running !== null)}
                  >
                    Import
                  </button>
                  <button className="btn btn-sm" onClick={() => setSeed(null)}>
                    Cancel
                  </button>
                </div>
              </div>
            ) : null}
          </>
        ) : null}

        {outcome ? (
          <div className={outcome.ok ? "si-result" : "si-error"} role={outcome.ok ? "status" : "alert"} data-testid="si-outcome">
            {outcome.text}
          </div>
        ) : null}

        <div className="si-dialog-foot">
          <button className="btn btn-sm" onClick={importDryRun} disabled={running !== null}>
            Import codes from INDEX.csv…
          </button>
          <span className="si-spacer" />
          <button className="btn" onClick={runExport} disabled={!gate.enabled} title={gate.reasons.join("\n")}>
            {running?.kind === "export" ? "Exporting…" : "Export…"}
          </button>
        </div>
        {!gate.enabled && plan ? (
          <ul className="si-reasons muted si-small" aria-label="Why Export is disabled">
            {gate.reasons.map((r) => (
              <li key={r}>{r}</li>
            ))}
          </ul>
        ) : null}
      </div>
    </div>
  );
}
