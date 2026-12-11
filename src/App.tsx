import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { NewJobScreen } from "./screens/NewJobScreen";
import { JobsScreen } from "./screens/JobsScreen";
import { JobDetailScreen } from "./screens/JobDetailScreen";
import { MoleculesScreen } from "./screens/MoleculesScreen";
import { ReactionsScreen } from "./screens/ReactionsScreen";
import { ManualScreen } from "./screens/ManualScreen";
import { SettingsScreen } from "./screens/SettingsScreen";
import type { Job, SidecarState, SidecarStatus } from "./types";
import { mintSeedId, type DraftSeed } from "./screens/new-job-draft";
import type { GroupSelection } from "./groups/tree";
import { queueCounts } from "./jobs/status";
import { reloadLocalMaxcore } from "./memory/local-maxcore";
import { useActiveProject } from "./groups/active-project";
import "./styles/app.css";

interface QueueInfo {
  running: number;
  queued: number;
  paused: boolean;
}

/** New Job's `seed` is what a navigation brings into the draft (a molecule, a job to iterate, a
 *  conformer scene), with the id that makes its consumption idempotent (ADR-026 items 6, 7). The
 *  tab button carries no seed: New Job shows the draft as it was left. */
type Screen =
  | { kind: "new-job"; seed?: DraftSeed; seedId?: number }
  /** `createdNotice`: New Job's Create landed here with a job created without a recorded source
   *  (ADR-031 §4) — its one-line warning. */
  | { kind: "jobs"; createdNotice?: string }
  | { kind: "molecules" }
  | { kind: "reactions" }
  | { kind: "manual" }
  | { kind: "settings" }
  | {
      kind: "job-detail";
      jobId: string;
      autoRun: boolean;
      runTarget: string | null;
      fanoutChild: boolean;
      /** The warning of a job just created without a recorded source (ADR-031 §4), or null. */
      createdNotice: string | null;
    };

const DOT_COLOR: Record<SidecarState, string> = {
  healthy: "var(--ok)",
  starting: "var(--warn)",
  stale: "var(--warn)",
  down: "var(--err)",
};

const STATUS_LABEL: Record<SidecarState, string> = {
  healthy: "Sidecar healthy",
  starting: "Sidecar starting…",
  stale: "Sidecar STALE — restart the app",
  down: "Sidecar down",
};

const TABS: {
  id: "new-job" | "jobs" | "molecules" | "reactions" | "manual" | "settings";
  label: string;
}[] = [
  { id: "new-job", label: "New Job" },
  { id: "jobs", label: "Jobs" },
  { id: "molecules", label: "Molecules" },
  { id: "reactions", label: "Reactions" },
  { id: "manual", label: "Manual" },
  { id: "settings", label: "Settings" },
];

function App() {
  const [screen, setScreen] = useState<Screen>({ kind: "new-job" });
  // The local accessor's cache of this machine's default %maxcore (ADR-024 o26.13.4) — the New Job
  // form's default and the CREST buffer's; the fan-outs fit theirs per target (o27.3). Loaded once at
  // start; Settings re-reads it when the CPU preset is saved. 2000 until it loads.
  useEffect(() => {
    void reloadLocalMaxcore();
  }, []);
  // The active project (ADR-030 §1): `active_project` read once at start; every load of the group
  // list judges it (`revalidate`), so a read that answers late is still checked against the list.
  useEffect(() => {
    void useActiveProject.getState().load();
  }, []);
  const [sidecar, setSidecar] = useState<SidecarStatus | null>(null);
  const [orcaPath, setOrcaPath] = useState("");
  const [queue, setQueue] = useState<QueueInfo>({ running: 0, queued: 0, paused: false });
  // The active job-group selection (Phase 4.7.3). Lifted here — the SINGLE source of
  // truth — because it must survive a tab switch to "New Job" (its destination picker offers
  // it as a suggestion, ADR-030 §2) as well as drive the Jobs sidebar filter. React-only, not
  // persisted across restarts. `activeGroupId` is a real group, else null — never a default.
  const [groupSelection, setGroupSelection] = useState<GroupSelection>({ kind: "all" });
  const activeGroupId = groupSelection.kind === "group" ? groupSelection.id : null;
  // The Molecules sidebar's own selection (ADR-030 "Clarifications at U3", item 2): lifted here for
  // the same reason (the screen remounts on navigation), separate from the Jobs one, not persisted.
  // The active project is shared (the `active-project` store).
  const [moleculeSelection, setMoleculeSelection] = useState<GroupSelection>({ kind: "all" });

  // A seeding navigation to New Job: a fresh id from the draft module's counter (not App's, so a dev
  // HMR reset of App cannot mint an id already consumed).
  const seedNewJob = useCallback((seed: DraftSeed) => {
    setScreen({ kind: "new-job", seed, seedId: mintSeedId() });
  }, []);

  // `runTarget` is where an `autoRun` submits (New Job's or a fan-out's "Run on" choice); null = this
  // machine. `fanoutChild`: a navigating refine's child (ADR-024 o27.12.2) — a refused server submit
  // then says it was fitted for that server. `createdNotice`: the create that opens the view came back
  // without a recorded source (ADR-031 §4) — said once, on the view it lands on.
  const openDetail = useCallback(
    (
      jobId: string,
      autoRun: boolean,
      runTarget: string | null = null,
      opts: { fanoutChild?: boolean; createdNotice?: string | null } = {},
    ) => {
      setScreen({
        kind: "job-detail",
        jobId,
        autoRun,
        runTarget,
        fanoutChild: opts.fanoutChild ?? false,
        createdNotice: opts.createdNotice ?? null,
      });
    },
    [],
  );

  const refreshSidecar = useCallback(async () => {
    try {
      setSidecar(await invoke<SidecarStatus>("get_sidecar_status"));
    } catch {
      setSidecar({ status: "down", port: null });
    }
  }, []);

  const refreshQueue = useCallback(async () => {
    try {
      const [jobs, paused] = await Promise.all([
        invoke<Job[]>("list_jobs"),
        invoke<boolean>("is_queue_paused"),
      ]);
      // `cancelling` counts as running: the server is still busy with it (ADR-024 o22.14.8).
      setQueue({ ...queueCounts(jobs), paused });
    } catch {
      /* backend not ready / plain browser — leave the last known counts */
    }
  }, []);

  const togglePause = useCallback(async () => {
    const next = !queue.paused;
    try {
      await invoke(next ? "pause_queue" : "resume_queue");
      // Flip locally right away so the label updates without waiting for the
      // refreshQueue round-trip.
      setQueue((q) => ({ ...q, paused: next }));
    } catch {
      /* surfaced elsewhere */
    } finally {
      refreshQueue();
    }
  }, [queue.paused, refreshQueue]);

  const loadOrcaPath = useCallback(async () => {
    try {
      const settings = await invoke<Record<string, string>>("get_settings");
      setOrcaPath(settings.orca_path ?? "");
    } catch {
      /* surfaced on the Settings screen */
    }
  }, []);

  useEffect(() => {
    loadOrcaPath();
    refreshSidecar();
    refreshQueue();
    const id = setInterval(() => {
      refreshSidecar();
      refreshQueue();
    }, 5000);
    // Update queue counts promptly as jobs transition.
    const unlisten = listen("job:status", () => refreshQueue());
    return () => {
      clearInterval(id);
      unlisten.then((fn) => fn());
    };
  }, [loadOrcaPath, refreshSidecar, refreshQueue]);

  // The Jobs tab stays highlighted while drilled into a job's detail.
  const activeTab = screen.kind === "job-detail" ? "jobs" : screen.kind;

  // Adaptive queue label: activity → "1 running, 2 waiting"; empty → "idle" or
  // "paused". Paused is always shown (even with an empty queue) so it can't be
  // missed — a silently-not-starting queue is the failure this guards against.
  const queueParts: string[] = [];
  if (queue.running > 0) queueParts.push(`${queue.running} running`);
  if (queue.queued > 0) queueParts.push(`${queue.queued} waiting`);
  const queueLabel = queueParts.length
    ? queueParts.join(", ") + (queue.paused ? " (paused)" : "")
    : queue.paused
      ? "paused"
      : "idle";

  return (
    <div className="app">
      <header className="topbar">
        <span className="brand">OrcaStudio</span>
        <nav className="tabs">
          {TABS.map((t) => (
            <button
              key={t.id}
              className={"tab" + (activeTab === t.id ? " active" : "")}
              onClick={() => setScreen({ kind: t.id })}
            >
              {t.label}
            </button>
          ))}
        </nav>
      </header>

      {screen.kind === "new-job" ? (
        <NewJobScreen
          onCreatedDraft={(createdNotice) => setScreen({ kind: "jobs", createdNotice })}
          onOpenDetail={openDetail}
          seed={screen.seed}
          seedId={screen.seedId}
          activeGroupId={activeGroupId}
        />
      ) : screen.kind === "jobs" ? (
        <JobsScreen
          onOpenDetail={openDetail}
          createdNotice={screen.createdNotice ?? null}
          queuePaused={queue.paused}
          selection={groupSelection}
          onSelectionChange={setGroupSelection}
        />
      ) : screen.kind === "molecules" ? (
        <MoleculesScreen
          onUseMolecule={(molecule) => seedNewJob({ kind: "molecule", molecule })}
          selection={moleculeSelection}
          onSelectionChange={setMoleculeSelection}
        />
      ) : screen.kind === "reactions" ? (
        <ReactionsScreen onOpenJob={(jobId) => openDetail(jobId, false)} />
      ) : screen.kind === "manual" ? (
        <ManualScreen />
      ) : screen.kind === "settings" ? (
        <SettingsScreen />
      ) : (
        // `key`: opening another job from inside a job view (a refine child, a fan-out) remounts
        // the view — no log, convergence points, row, notice or remote record carries over, and
        // the new job's listeners, watch and backfill start clean (verifier M1).
        <JobDetailScreen
          key={screen.jobId}
          jobId={screen.jobId}
          autoRun={screen.autoRun}
          runTarget={screen.runTarget}
          fanoutChild={screen.fanoutChild}
          createdNotice={screen.createdNotice}
          onBack={() => setScreen({ kind: "jobs" })}
          onIterate={(job) => seedNewJob({ kind: "iteration", job })}
          onUseConformer={(seed) => (seed ? seedNewJob(seed) : setScreen({ kind: "new-job" }))}
          onOpenJob={(id) => openDetail(id, false)}
          onOpenAndRun={(id, target, createdNotice) => openDetail(id, true, target, { fanoutChild: true, createdNotice })}
        />
      )}

      <footer className="statusbar">
        <span
          className={
            "status-sidecar" + (sidecar?.status === "stale" ? " status-stale" : "")
          }
        >
          <span
            className="status-dot"
            style={{ background: sidecar ? DOT_COLOR[sidecar.status] : "#4b5563" }}
          />
          {sidecar ? STATUS_LABEL[sidecar.status] : "Checking…"}
          {sidecar?.status === "stale" && sidecar.version
            ? ` (running ${sidecar.version}, need ${sidecar.expected_version})`
            : sidecar?.port
              ? ` :${sidecar.port}`
              : ""}
        </span>
        <span>
          ORCA: <span className="mono">{orcaPath || "not configured"}</span>
        </span>
        <span className="row" style={{ gap: 8 }}>
          <span className={queue.paused ? "queue-paused" : undefined}>
            Queue: {queueLabel}
          </span>
          <button
            className="btn btn-sm"
            onClick={togglePause}
            title={
              queue.paused
                ? "Resume the queue"
                : "Pause the queue — the running job finishes, but no queued job starts"
            }
          >
            {queue.paused ? "Resume" : "Pause"}
          </button>
        </span>
      </footer>
    </div>
  );
}

export default App;
