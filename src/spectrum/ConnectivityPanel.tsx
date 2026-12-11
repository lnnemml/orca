import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import type { Job, ParsedResults, Pathway, Reaction, RemoteState } from "../types";
import { buildConnectivityChildren, connectivityFrames, imaginaryModeOf } from "../scene/connectivity";
import { createOptTsJob, unrecordedWarnings } from "../jobs/lineage";
import { UnrecordedWarnings } from "../jobs/UnrecordedWarnings";
import { reactantHint } from "../reactions/compare";
import { GroupPicker } from "../groups/GroupPicker";
import { useGroupPicker, useJobGroupId } from "../groups/useGroupPicker";
import { fanoutReport, keepsGoing, runFanout, type FanoutTarget } from "../jobs/fanout";
import {
  childLabel,
  isConnectivityChildTerminal,
  isNotFound,
  resetRefusal,
  type ChildRead,
} from "../jobs/fanout-children";
import { FanoutRunOn, runsOnText, tauriFanoutDeps, useFanoutTarget, useRemoteRecords } from "../jobs/fanout-hooks";
import {
  connectivityVerdict,
  reactionCoordinateChanges,
  DEFAULT_CONNECTIVITY_DELTA_ANGSTROM,
  type Geometry,
} from "./mode";

/** What the panel remembers per TS job (`localStorage`, no schema change): the children it created —
 *  `backwardId` null when only the forward child could be created (ADR-024 o27.14.4) — and the run
 *  target chosen at the click (absent in an entry from before o27). */
interface StoredChildren {
  forwardId: string;
  backwardId: string | null;
  target?: FanoutTarget;
}

/** A stored entry, or null when absent or unreadable. */
function readStored(storageKey: string): StoredChildren | null {
  try {
    const raw = localStorage.getItem(storageKey);
    if (!raw) return null;
    const v = JSON.parse(raw) as Partial<StoredChildren>;
    return typeof v.forwardId === "string" ? { forwardId: v.forwardId, backwardId: v.backwardId ?? null, target: v.target } : null;
  } catch {
    return null;
  }
}

/**
 * Connectivity check on a LOCATED transition state (Stage E2). Displaces the TS ±δ
 * along its single imaginary mode, creates TWO plain-Opt children (the app generates
 * BOTH geometries — no manual forward/backward mix-up), and, once both relax, reports
 * whether they reached two distinct basins. The imaginary mode IS the reaction
 * coordinate; see `wiki/orca/connectivity.md`.
 *
 * The children run on the target chosen beside the button — the TS's own preselected — through the
 * shared fan-out core (ADR-024 o27): `%maxcore` fitted for that target before anything is created,
 * both ids recorded right after the create (state + `localStorage`, keyed by the TS job), backward
 * submitted only once forward is queued or waiting for the slot. Honest-absent throughout: while a
 * child is running / has not parsed / failed, the panel says so and never fabricates a verdict.
 */
export function ConnectivityPanel({
  tsJobId,
  tsJobTitle,
  results,
  sourceBackendId,
  onOpenJob,
}: {
  tsJobId: string;
  tsJobTitle: string;
  results: ParsedResults;
  /** Where the TS ran: the preselected "Run on" (o27.2). */
  sourceBackendId: string | null;
  /** Open a child to look at it — never runs it (o27.12.1). */
  onOpenJob: (jobId: string) => void;
}) {
  const f = results.frequencies;
  const storageKey = `orcastudio.connectivity.${tsJobId}`;

  const [delta, setDelta] = useState(DEFAULT_CONNECTIVITY_DELTA_ANGSTROM);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // What the last Verify did (a counted report, every draft named, and each child created without a
  // recorded source — ADR-031 §4) or why Reset was refused.
  const [message, setMessage] = useState<{ text: string; tone: "ok" | "warn"; unrecorded?: string[] } | null>(null);
  // ONE destination-group picker governs BOTH children (forward + backward): defaults to the
  // TS job's group (the source), overridable. Not the active sidebar group (unit 2b).
  const picker = useGroupPicker(useJobGroupId(tsJobId));
  const runOn = useFanoutTarget(sourceBackendId);
  const [children, setChildren] = useState<StoredChildren | null>(() => readStored(storageKey));
  const [fwd, setFwd] = useState<ChildView | null>(null);
  const [bwd, setBwd] = useState<ChildView | null>(null);
  const childIds = useMemo(
    () => (children ? [children.forwardId, ...(children.backwardId ? [children.backwardId] : [])] : []),
    [children],
  );
  // The children's remote records (o27.12.3): their labels come from the detail's own view.
  const records = useRemoteRecords(childIds);

  // "Study from this OptTS" (Stage F3): once BOTH connectivity children are parsed, turn the TS +
  // its two children into a reaction study. The user DESIGNATES which child is the reactant basin
  // (default = the higher-energy endpoint HINT — an early-TS reading; the user chooses). `""` =
  // use the hint. Isolated in its own fresh reaction so the reactant-reference (a Σ of one) never
  // collides with a scan pathway's fragment-sum reference.
  const [reactantSel, setReactantSel] = useState<"forward" | "backward" | "">("");
  const [studyBusy, setStudyBusy] = useState(false);
  const [studyMsg, setStudyMsg] = useState<string | null>(null);
  const [studyError, setStudyError] = useState<string | null>(null);

  // The imaginary mode — extracted ONCE from the parsed .hess (reused, never re-parsed): the single
  // negative frequency's `.hess` column `imagIdx` and its flat 3N vector. `imagIdx` is the frame the
  // children claim (ADR-031 §4).
  const imaginaryMode = useMemo(() => imaginaryModeOf(f), [f]);

  // Poll the children until each is at rest (or gone); read results once a child is parsed.
  useEffect(() => {
    if (!children) return;
    let live = true;
    const read = async (id: string, before: ChildView | null): Promise<ChildView> => {
      try {
        const j = await invoke<Job>("get_job", { id });
        const res = j.status === "parsed" ? await invoke<ParsedResults | null>("read_job_results", { id }) : null;
        return { id, read: { kind: "read", job: j }, results: res };
      } catch (e) {
        // A deleted child is gone (o27.14.1); any other failure is transient — keep what we had.
        if (isNotFound(e)) return { id, read: { kind: "gone" }, results: null };
        return before ?? { id, read: { kind: "unread" }, results: null };
      }
    };
    const poll = async () => {
      const [a, b] = await Promise.all([
        read(children.forwardId, fwd),
        children.backwardId ? read(children.backwardId, bwd) : Promise.resolve(null),
      ]);
      if (!live) return;
      setFwd(a);
      setBwd(b);
    };
    void poll();
    const timer = setInterval(() => {
      // Stop once every child is at rest or gone.
      if (atRest(fwd) && (children.backwardId === null || atRest(bwd))) return;
      void poll();
    }, 2000);
    return () => {
      live = false;
      clearInterval(timer);
    };
    // The poll restarts when a child's status or message changes (as before: on the status).
  }, [children, fwd?.read.kind, bwd?.read.kind, statusKey(fwd), statusKey(bwd)]); // eslint-disable-line react-hooks/exhaustive-deps

  const disabled = !f || f.imaginary_count !== 1 || imaginaryMode == null;

  const persist = useCallback(
    (next: StoredChildren) => {
      try {
        localStorage.setItem(storageKey, JSON.stringify(next));
      } catch {
        /* persistence is best-effort; the session still has the ids in state */
      }
      setFwd(null);
      setBwd(null);
      setChildren(next);
    },
    [storageKey],
  );

  const onVerify = useCallback(async () => {
    if (disabled || creating || imaginaryMode == null) return;
    // The run target is read once, at the click (o27.2): the fit and both submits get this value.
    const target = runOn.read();
    setCreating(true);
    setError(null);
    setMessage(null);
    try {
      // Read the TS job's OWN input as the context (method/solvation/charge) — never
      // reconstruct it. The pure builder inherits + asserts (c, m), method/solvation and %maxcore.
      let ts: Job;
      try {
        ts = await invoke<Job>("get_job", { id: tsJobId });
      } catch (e) {
        setError(`could not read the TS job: ${String(e)} — no job was created`);
        return;
      }
      const tsGeometry: Geometry = results.final_geometry;
      const frames = connectivityFrames(imaginaryMode.imagIdx, delta);
      // Reuse the GENERIC source-agnostic child-create path (create_optts_job): source = the TS
      // job, so both children join the TS's pathway. Nothing here is OptTS/scan-specific.
      const result = await runFanout(
        {
          readTarget: () => target,
          build: (mib) => {
            const { forwardInput, backwardInput } = buildConnectivityChildren(ts.input_content, tsGeometry, imaginaryMode.vector, delta, mib);
            return [forwardInput, backwardInput];
          },
          // Both ids are recorded right after the create, before any submit (o27.5, o27.14.4): a
          // new Verify can never create a third and fourth child while two are live.
          run: {
            kind: "createAllThenSubmit",
            onCreated: (jobs) => persist({ forwardId: jobs[0].id, backwardId: jobs[1]?.id ?? null, target }),
          },
        },
        {
          // ONE picker → BOTH children land in the one picked group (default = the TS's group).
          ...tauriFanoutDeps((id) => picker.assignPicked(id)),
          // Child i claims frame i: forward `+δ`, backward `−δ` along `.hess` column `imagIdx`.
          create: (input, i) =>
            createOptTsJob({
              sourceJobId: tsJobId,
              sourceFrame: frames[i],
              title: i === 0 ? `Connectivity → forward — ${tsJobTitle}` : `Connectivity ← backward — ${tsJobTitle}`,
              inputContent: input,
            }),
        },
      );
      if (result.kind === "notCreated") {
        setError(fanoutReport(result));
        return;
      }
      const clean =
        result.failure === null &&
        result.notCreated === 0 &&
        result.children.every((c) => c.kind === "submitted" && keepsGoing(c.submit.outcome));
      setMessage({
        text: `Connectivity check ${runsOnText(result.target)}: ${fanoutReport(result)}`,
        tone: clean ? "ok" : "warn",
        unrecorded: unrecordedWarnings(result.children.map((c) => c.job)),
      });
    } finally {
      setCreating(false);
    }
  }, [disabled, creating, imaginaryMode, tsJobId, tsJobTitle, results, delta, picker, runOn, persist]);

  const onReset = useCallback(() => {
    // Never while a child is live, briefly not while one is unread; a deleted one allows it (o27.14.1).
    const reads: ChildRead[] = [fwd?.read ?? { kind: "unread" }];
    if (children?.backwardId) reads.push(bwd?.read ?? { kind: "unread" });
    const refused = resetRefusal(reads);
    if (refused !== null) {
      setMessage({ text: `Reset refused: ${refused}`, tone: "warn" });
      return;
    }
    try {
      localStorage.removeItem(storageKey);
    } catch {
      /* ignore */
    }
    setChildren(null);
    setFwd(null);
    setBwd(null);
    setError(null);
    setMessage(null);
  }, [storageKey, fwd, bwd, children]);

  if (!f || f.imaginary_count !== 1) return null;

  return (
    <section>
      <div className="section-title" style={{ fontSize: 12 }}>
        Connectivity check (± imaginary mode)
      </div>
      <div className="mono" style={{ fontSize: 12, color: "var(--muted)", marginBottom: 6 }}>
        The imaginary mode is the reaction coordinate — displace the TS ±δ along it and
        relax (plain Opt) to see the two basins it connects.
      </div>

      {!children ? (
        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <label className="mono" style={{ fontSize: 12, display: "flex", alignItems: "center", gap: 4 }}>
            δ (Å)
            <input
              type="number"
              className="input"
              style={{ width: 72 }}
              min={0.1}
              max={1.5}
              step={0.1}
              value={delta}
              onChange={(e) => setDelta(Number(e.target.value))}
            />
          </label>
          <button
            className="btn btn-sm btn-primary"
            disabled={disabled || creating}
            title={
              disabled
                ? "Needs a located TS with exactly one imaginary mode"
                : "Create two plain-Opt children displaced ±δ along the imaginary mode"
            }
            onClick={onVerify}
          >
            {creating ? "Creating…" : "Verify connectivity (± imaginary mode)"}
          </button>
          <FanoutRunOn choice={runOn} disabled={creating} />
          <div
            className="scan-control"
            title="Destination group for BOTH connectivity children (forward + backward)"
          >
            group
            <GroupPicker
              compact
              groups={picker.groups}
              value={picker.pickedGroupId}
              onChange={picker.onChange}
              sourceGroupId={picker.sourceGroupId}
              recent={picker.recent}
              projectRootId={picker.projectRootId}
              onCreateSubgroup={picker.onCreateSubgroup}
              aria-label="Destination group for the connectivity children"
            />
          </div>
        </div>
      ) : (
        <ConnectivityVerdict
          fwd={fwd}
          bwd={children.backwardId ? bwd : null}
          hasBackward={children.backwardId !== null}
          records={records}
          ranOn={children.target ?? null}
          tsGeometry={results.final_geometry}
          onOpenJob={onOpenJob}
          onReset={onReset}
        />
      )}

      {message ? (
        <div className={`banner ${message.tone}`} style={{ marginTop: 6 }} data-testid="connectivity-message">
          {message.text}
        </div>
      ) : null}
      {message?.unrecorded ? <UnrecordedWarnings lines={message.unrecorded} /> : null}
      {error ? (
        <div className="banner err" style={{ marginTop: 6 }} data-testid="connectivity-error">
          Connectivity check: {error}
        </div>
      ) : null}

      {/* Stage F3 — a reaction STUDY from this OptTS: shown once both children are parsed. */}
      {children && children.backwardId && fwd?.results && bwd?.results ? (
        <StudyFromOptTs
          tsJobId={tsJobId}
          tsJobTitle={tsJobTitle}
          forwardId={children.forwardId}
          backwardId={children.backwardId}
          forwardEnergy={fwd.results.final_energy_eh}
          backwardEnergy={bwd.results.final_energy_eh}
          reactantSel={reactantSel}
          setReactantSel={setReactantSel}
          busy={studyBusy}
          setBusy={setStudyBusy}
          msg={studyMsg}
          setMsg={setStudyMsg}
          error={studyError}
          setError={setStudyError}
        />
      ) : null}
    </section>
  );
}

/**
 * "Study from this OptTS" (Stage F3): create a FRESH, isolated reaction from the located TS + its
 * two connectivity children, attach all three to one pathway, and add the user-designated reactant
 * child as the reactant reference (a Σ of one — the connectivity reactant BASIN). Reuses the
 * existing reaction/pathway/reference commands (no new command). The reactant defaults to the
 * higher-energy endpoint (a hint) but is the user's explicit choice, changeable later in the
 * Reactions screen's reactant-reference section.
 */
function StudyFromOptTs({
  tsJobId,
  tsJobTitle,
  forwardId,
  backwardId,
  forwardEnergy,
  backwardEnergy,
  reactantSel,
  setReactantSel,
  busy,
  setBusy,
  msg,
  setMsg,
  error,
  setError,
}: {
  tsJobId: string;
  tsJobTitle: string;
  forwardId: string;
  backwardId: string;
  forwardEnergy: number | null;
  backwardEnergy: number | null;
  reactantSel: "forward" | "backward" | "";
  setReactantSel: (v: "forward" | "backward" | "") => void;
  busy: boolean;
  setBusy: (b: boolean) => void;
  msg: string | null;
  setMsg: (m: string | null) => void;
  error: string | null;
  setError: (e: string | null) => void;
}) {
  // The default reactant = the higher-energy endpoint (hint); null if energies can't be compared.
  const hint = reactantHint(forwardEnergy, backwardEnergy);
  const effectiveReactant = reactantSel || (hint === "b" ? "backward" : "forward");

  const createStudy = async () => {
    if (busy || msg) return;
    setBusy(true);
    setError(null);
    try {
      const reactantId = effectiveReactant === "backward" ? backwardId : forwardId;
      const reaction = await invoke<Reaction>("create_reaction", {
        name: `Study: ${tsJobTitle}`,
        description: "OptTS TS + connectivity children (located ΔE‡/ΔG‡ vs the reactant basin)",
      });
      const pathway = await invoke<Pathway>("create_pathway", {
        reactionId: reaction.id,
        label: "located TS",
      });
      // Attach the TS + both children to the one pathway (the compare builder gathers them).
      await invoke("attach_job_to_pathway", { jobId: tsJobId, pathwayId: pathway.id });
      await invoke("attach_job_to_pathway", { jobId: forwardId, pathwayId: pathway.id });
      await invoke("attach_job_to_pathway", { jobId: backwardId, pathwayId: pathway.id });
      // The designated reactant child = the reactant reference (a Σ of one — the basin).
      await invoke("add_reference_job", { reactionId: reaction.id, jobId: reactantId });
      setMsg(
        `Created reaction “${reaction.name}” with the ${effectiveReactant} child as the reactant ` +
          `basin. Open the Reactions screen for the located ΔE‡/ΔG‡ (change the reactant there anytime).`,
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const fmt = (e: number | null) => (e != null ? `${e.toFixed(6)} Eh` : "no energy");

  return (
    <div style={{ marginTop: 12, borderTop: "1px solid var(--border)", paddingTop: 10 }}>
      <div className="section-title" style={{ fontSize: 12 }}>
        Reaction study from this TS (located ΔE‡/ΔG‡)
      </div>
      {msg ? (
        <div className="banner ok" style={{ marginTop: 6 }}>
          {msg}
        </div>
      ) : (
        <>
          <div className="mono" style={{ fontSize: 12, color: "var(--muted)", marginBottom: 6 }}>
            Turn this TS + its two basins into a reaction study. Designate which basin is the{" "}
            <strong>reactant</strong> (the barrier is measured vs it — the associated complex, not
            separated fragments). Default = the higher-energy endpoint.
          </div>
          <div style={{ display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap" }}>
            <label className="scan-control" style={{ fontSize: 12 }}>
              reactant basin
              <select
                className="select select-sm"
                value={effectiveReactant}
                onChange={(e) => setReactantSel(e.target.value as "forward" | "backward")}
              >
                <option value="forward">forward ({fmt(forwardEnergy)})</option>
                <option value="backward">backward ({fmt(backwardEnergy)})</option>
              </select>
            </label>
            <button className="btn btn-sm btn-primary" disabled={busy} onClick={createStudy}>
              {busy ? "Creating…" : "Study from this OptTS"}
            </button>
          </div>
        </>
      )}
      {error ? (
        <div className="banner err" style={{ marginTop: 6 }}>
          Could not create the study: {error}
        </div>
      ) : null}
    </div>
  );
}

/** One child as the panel sees it: its read (row, not yet read, or gone) and, once parsed, its results. */
interface ChildView {
  id: string;
  read: ChildRead<Job>;
  results: ParsedResults | null;
}

/** A child that needs no more polling: at rest (`isConnectivityChildTerminal`, o27.6) or gone. */
function atRest(c: ChildView | null): boolean {
  if (!c) return false;
  if (c.read.kind === "gone") return true;
  return c.read.kind === "read" && isConnectivityChildTerminal(c.read.job);
}

/** What restarts the poll: a child's status and message. */
function statusKey(c: ChildView | null): string {
  return c?.read.kind === "read" ? `${c.read.job.status}|${c.read.job.error_message ?? ""}` : "";
}

/** The verdict once (or before) both children have relaxed. Honest-pending: no verdict
 * is shown until BOTH are parsed; a failed or lost child is reported with its message. */
function ConnectivityVerdict({
  fwd,
  bwd,
  hasBackward,
  records,
  ranOn,
  tsGeometry,
  onOpenJob,
  onReset,
}: {
  fwd: ChildView | null;
  bwd: ChildView | null;
  hasBackward: boolean;
  records: ReadonlyMap<string, RemoteState | null>;
  /** The target chosen at the click (null for an entry from before o27). */
  ranOn: FanoutTarget | null;
  tsGeometry: Geometry;
  onOpenJob: (jobId: string) => void;
  onReset: () => void;
}) {
  const bothParsed = fwd?.results != null && bwd?.results != null;
  const rows = [fwd, bwd].flatMap((c) => (c?.read.kind === "read" ? [c.read.job] : []));
  const broken = rows.filter((j) => j.status === "failed" || j.status === "lost");

  let body: React.ReactNode;
  if (broken.length > 0) {
    body = (
      <div className="banner err" data-testid="connectivity-failed">
        {broken.map((j) => (
          <div key={j.id}>
            “{j.title}” {j.status === "lost" ? "was lost on the server" : "failed"} — connectivity is undetermined
            {j.error_message ? `: ${j.error_message}` : "."}
          </div>
        ))}
      </div>
    );
  } else if (!hasBackward) {
    body = (
      <div className="banner warn">
        Only the forward child was created — connectivity cannot be decided. Reset and verify again.
      </div>
    );
  } else if (!bothParsed) {
    const word = (c: ChildView | null) => (c?.read.kind === "read" ? c.read.job.status : c?.read.kind === "gone" ? "deleted" : "…");
    body = (
      <div className="mono" style={{ fontSize: 12, color: "var(--muted)" }}>
        pending — forward: <strong>{word(fwd)}</strong>, backward: <strong>{word(bwd)}</strong> (verdict appears when
        both parse{ranOn ? `; both ${runsOnText(ranOn)}` : ""})
      </div>
    );
  } else {
    body = (
      <VerdictBody
        forward={fwd!.results!.final_geometry}
        backward={bwd!.results!.final_geometry}
        ts={tsGeometry}
      />
    );
  }

  return (
    <div style={{ display: "grid", gap: 6 }}>
      <div style={{ display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap" }}>
        <ChildBadge label="forward →" child={fwd} records={records} onOpenJob={onOpenJob} />
        {hasBackward ? <ChildBadge label="← backward" child={bwd} records={records} onOpenJob={onOpenJob} /> : null}
        <button className="btn btn-sm" onClick={onReset} title="Forget these children and start over">
          reset
        </button>
      </div>
      {body}
    </div>
  );
}

/** A child's badge: the detail's own label (`childLabel`, o27.6); a click only OPENS it, never runs it
 *  (the view-only `onOpenJob`, o27.12.1). */
function ChildBadge({
  label,
  child,
  records,
  onOpenJob,
}: {
  label: string;
  child: ChildView | null;
  records: ReadonlyMap<string, RemoteState | null>;
  onOpenJob: (jobId: string) => void;
}) {
  let badge: React.ReactNode;
  if (child?.read.kind === "read") {
    const job = child.read.job;
    badge = (
      <button
        onClick={() => onOpenJob(job.id)}
        title="Open this job"
        aria-label={`Open the ${label} child`}
        style={{ background: "none", border: "none", padding: 0, cursor: "pointer" }}
      >
        <span className={`badge ${job.status}`}>{childLabel(job, records.get(job.id) ?? null)}</span>
      </button>
    );
  } else if (child?.read.kind === "gone") {
    badge = <span className="badge">deleted</span>;
  } else {
    badge = <span className="badge">…</span>;
  }
  return (
    <span className="mono" style={{ fontSize: 12 }}>
      {label} {badge}
    </span>
  );
}

/** The computed verdict + the reaction-coordinate distances (which is reactant/product).
 * Wrapped so a geometry-shape mismatch (should not happen) surfaces as an honest error,
 * never a crash. */
function VerdictBody({
  forward,
  backward,
  ts,
}: {
  forward: Geometry;
  backward: Geometry;
  ts: Geometry;
}) {
  let verdict: ReturnType<typeof connectivityVerdict>;
  let coords: ReturnType<typeof reactionCoordinateChanges>;
  try {
    verdict = connectivityVerdict(forward, backward, ts);
    coords = reactionCoordinateChanges(forward, backward, ts, 3);
  } catch (e) {
    return (
      <div className="banner err">Could not compare the endpoints: {String(e)}</div>
    );
  }

  return (
    <div style={{ display: "grid", gap: 6 }}>
      <div style={{ fontSize: 13 }}>
        {verdict.distinctBasins ? (
          <span style={{ color: "var(--ok, #2a7)" }}>
            ✓ forward and backward relaxed to two distinct minima — this TS connects two
            basins
          </span>
        ) : (
          <span className="muted">
            forward and backward did not separate into two basins — they may have relaxed
            back to the TS (try a larger δ) or to the same minimum
          </span>
        )}
      </div>
      <table className="mono" style={{ fontSize: 12, borderCollapse: "collapse" }}>
        <thead>
          <tr style={{ color: "var(--muted)" }}>
            <th style={{ textAlign: "left", paddingRight: 12 }}>bond (Å)</th>
            <th style={{ textAlign: "right", paddingLeft: 12 }}>forward</th>
            <th style={{ textAlign: "right", paddingLeft: 12 }}>TS</th>
            <th style={{ textAlign: "right", paddingLeft: 12 }}>backward</th>
          </tr>
        </thead>
        <tbody>
          {coords.map((c) => (
            <tr key={`${c.i}-${c.j}`}>
              <td style={{ paddingRight: 12 }}>
                {c.elements[0]}
                {c.i}–{c.elements[1]}
                {c.j}
              </td>
              <td style={{ textAlign: "right", paddingLeft: 12 }}>
                {c.distForwardAngstrom.toFixed(3)}
              </td>
              <td style={{ textAlign: "right", paddingLeft: 12, color: "var(--muted)" }}>
                {c.distTsAngstrom.toFixed(3)}
              </td>
              <td style={{ textAlign: "right", paddingLeft: 12 }}>
                {c.distBackwardAngstrom.toFixed(3)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="mono" style={{ fontSize: 11, color: "var(--muted)" }}>
        endpoint separation {verdict.endpointSeparation.toFixed(3)} Å · forward−TS{" "}
        {verdict.fwdShiftFromTs.toFixed(3)} Å · backward−TS {verdict.bwdShiftFromTs.toFixed(3)} Å
        (max interatomic-distance change)
      </div>
    </div>
  );
}
