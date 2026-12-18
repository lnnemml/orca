import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm, message } from "@tauri-apps/plugin-dialog";

import type { Group, GroupDirectCounts, Job, JobStatus, RetargetResult, ServerProfile } from "../types";
import { formatEnergy, formatLaptopUtc, formatWallTime } from "../format";
import { GroupSidebar } from "../groups/GroupSidebar";
import type { GroupSelection } from "../groups/tree";
import { filterJobsInProject, selectionInProject } from "../groups/projects";
import { useActiveProject, useActiveProjectRootId } from "../groups/active-project";
import { filterJobsBySearch } from "../groups/search";
import { GroupPicker } from "../groups/GroupPicker";
import { createSubgroup } from "../groups/useGroupPicker";
import { readDirectCounts } from "../groups/direct-counts";
import { InlineRename } from "../jobs/InlineRename";
import { CopyId } from "../jobs/CopyId";
import { duplicateTitleRows, withoutSeconds } from "../jobs/job-id";
import { CancelButtons } from "../jobs/CancelButtons";
import { ClaudeBadge, DeleteHeldNote, DraftRunSlot, RetargetSelect, RowReason, SubmittingButton } from "../jobs/ClaudeMarks";
import { subscribeJobsReload } from "../jobs/jobs-reload";
import { clickCancelFamily, tauriBridge, trackRemoteStates, type RemoteStateTracker } from "../jobs/live-wiring";
import { bulkDeleteFlow, planBulkDelete } from "../jobs/bulk-delete";
import { bannerAfterClick, remoteView, retargetOptions, rowActions, runSlot, type CancelBusy, type CancelFamilyAction, type HeldRemoteState } from "../jobs/remote";
import { RemoteJobBadges } from "../jobs/RemotePanel";
import { STATUS_CHIPS } from "../jobs/status";
import { exportSelection, type CopyMode } from "../export/save";

interface JobsScreenProps {
  /** `runTarget` is where an `autoRun` submits: null = this machine, else a server profile id
   *  (`submit_job`'s `target`). A Claude draft's Run passes its stored target (ADR-027 M4c). */
  onOpenDetail: (jobId: string, autoRun: boolean, runTarget?: string | null) => void;
  /** Whether the queue is paused — surfaced on `queued` badges so a job that
   *  isn't starting shows why. */
  queuePaused: boolean;
  /** The active group selection (lifted to App — the single source of truth). It filters the
   *  table and is offered as a suggestion by the destination pickers; it is never a default. */
  selection: GroupSelection;
  onSelectionChange: (sel: GroupSelection) => void;
  /** New Job's Create landed here with a job created without a recorded source (ADR-031 §4): its
   *  one-line warning, or null. */
  createdNotice?: string | null;
}

export function JobsScreen({
  onOpenDetail,
  queuePaused,
  selection,
  onSelectionChange,
  createdNotice = null,
}: JobsScreenProps) {
  const [jobs, setJobs] = useState<Job[]>([]);
  const [groups, setGroups] = useState<Group[]>([]);
  // Whether a `list_groups` has answered: until then `groups` is empty for want of an answer, and
  // nothing may be judged against it (the selection guard below).
  const [groupsLoaded, setGroupsLoaded] = useState(false);
  const [loading, setLoading] = useState(true);
  // The active project (ADR-030 §1): only a root the last loaded list verified scopes anything.
  const projectRootId = useActiveProjectRootId();
  const projectNotice = useActiveProject((s) => s.notice);
  const [error, setError] = useState<string | null>(null);
  // What the last Cancel / Retry cancel / Undo cancel answered, in words (ADR-024 o22.14.7); on
  // arrival from New Job's Create, the created job's no-source warning (ADR-031 §4).
  const [notice, setNotice] = useState<string | null>(createdNotice);
  // The rows whose cancel-family click is in flight (their buttons are disabled meanwhile).
  const [cancelling, setCancelling] = useState<ReadonlyMap<string, "cancel" | "undo">>(new Map());
  const [movingJobId, setMovingJobId] = useState<string | null>(null);
  // The Claude draft whose "Change target…" is in flight. One retarget runs at a time on the screen, so
  // every row's select is disabled meanwhile (a pick on another row would be dropped by the guard). The
  // ref is the synchronous guard against a second pick in the same tick; the state draws the disabled
  // selects.
  const retargeting = useRef(false);
  const [retargetingId, setRetargetingId] = useState<string | null>(null);
  // Search/status filter — LOCAL to this screen (not lifted, not persisted). Composed
  // AFTER the group filter: the rendered rows are always filterJobsBySearch(filter
  // JobsByGroup(...)), so search narrows within the selected group's subtree.
  const [query, setQuery] = useState("");
  const [statuses, setStatuses] = useState<Set<JobStatus>>(new Set());
  // Multi-select for the selection export (the third projection, ADR-021). LOCAL to this
  // screen — like the search/status filter, it is NOT lifted and NOT persisted across restarts.
  // The Set is authoritative: a selection survives search/status/group-filter changes, so its
  // count reflects the FULL set even when some picked jobs are currently filtered out of view.
  const [selected, setSelected] = useState<Set<string>>(new Set());
  // Whether the Curated/Full chooser (mirroring GroupSidebar.runExport) is open.
  const [exportChoosing, setExportChoosing] = useState(false);
  // A "Delete selected" run in flight. The ref is the synchronous guard (a second click in the same
  // tick must do nothing); the state only draws the disabled "Deleting…" button.
  const bulkDeleting = useRef(false);
  const [bulkDeletingUi, setBulkDeletingUi] = useState(false);

  const toggleSelected = useCallback((id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  const clearSelection = useCallback(() => {
    setSelected(new Set());
    setExportChoosing(false);
  }, []);

  const toggleStatus = useCallback((s: JobStatus) => {
    setStatuses((prev) => {
      const next = new Set(prev);
      if (next.has(s)) next.delete(s);
      else next.add(s);
      return next;
    });
  }, []);

  const clearFilter = useCallback(() => {
    setQuery("");
    setStatuses(new Set());
  }, []);

  // The remote records of the listed live remote jobs (ADR-024 o19.6): one `job:remote-state`
  // listener for the screen's life, attached before any `remote_job_state` read (the tracker waits
  // for it), every value merged by `seq`. Each reload of the list re-reads the live remote jobs.
  const [remoteHeld, setRemoteHeld] = useState<ReadonlyMap<string, HeldRemoteState>>(new Map());
  const remoteTracker = useRef<RemoteStateTracker | null>(null);
  useEffect(() => {
    const tracker = trackRemoteStates(tauriBridge, setRemoteHeld, setError);
    remoteTracker.current = tracker;
    return () => {
      tracker.dispose();
      remoteTracker.current = null;
    };
  }, []);

  // The server profiles, read with every reload of the list: a Claude draft's Run names its stored
  // target's profile and judges whether it is a run target (`runSlot`, ADR-027 M4c item 3). `null`
  // = not read (loading, the read failed, or an answer that is not a list): such a draft then shows
  // a disabled Run, never Run and never a claim that its profile is gone. The read has its own
  // catch, so a profile failure never fails the job list.
  const [profiles, setProfiles] = useState<readonly ServerProfile[] | null>(null);
  // What is filed directly in each group (`group_direct_counts`), read with every reload of the
  // group list — the delete confirmation's job and molecule counts. `null` = not read (the read
  // failed): the confirmation says "any". Its own catch: a failed count never fails the list.
  const [directCounts, setDirectCounts] = useState<readonly GroupDirectCounts[] | null>(null);

  // Reloads overlap (a `job:status` reload, Refresh, a sidebar mutation): only the newest load's answer
  // is applied, so a superseded one never overwrites newer jobs and groups.
  const loadGen = useRef(0);
  const load = useCallback(async () => {
    const gen = ++loadGen.current;
    const token = useActiveProject.getState().beginGroupLoad();
    try {
      const [jobList, groupList, profileList, counts] = await Promise.all([
        invoke<Job[]>("list_jobs"),
        // Every load of the group list judges the active project; a failed one judges nothing.
        invoke<Group[]>("list_groups").catch((e: unknown) => {
          useActiveProject.getState().revalidate({ ok: false }, token);
          throw e;
        }),
        invoke<ServerProfile[]>("list_server_profiles").catch(() => null),
        readDirectCounts(),
      ]);
      if (gen !== loadGen.current) return;
      setJobs(jobList);
      setGroups(groupList);
      setGroupsLoaded(true);
      useActiveProject.getState().revalidate({ ok: true, items: groupList }, token);
      setProfiles(Array.isArray(profileList) ? profileList : null);
      setDirectCounts(counts);
      const liveRemote = jobList.filter((j) => remoteView(j, null).kind === "live").map((j) => j.id);
      void remoteTracker.current?.read(liveRemote);
    } catch (e) {
      if (gen === loadGen.current) setError(String(e));
    } finally {
      if (gen === loadGen.current) setLoading(false);
    }
  }, []);

  // Every cancel-family click goes through the one shared helper (o22.14.10, o22.14.14.1): it is
  // given the job id and the in-flight callback and nothing else. It reads the row and the record
  // from the backend itself, derives the offer, asks with the plugin's own dialog when that offer is
  // a remote job's first Cancel (re-checked after the dialog), and words the answer. Then the list
  // reloads (it re-reads the live remote records).
  const cancelFamily = useCallback(
    async (job: Job, action: CancelFamilyAction) => {
      // The banner is not cleared here: the next *answer* replaces it (`bannerAfterClick`); a declined
      // dialog or a click that offered nothing leaves it (o22.14.14.3).
      try {
        const outcome = await clickCancelFamily(action, {
          id: job.id,
          sending: (busy: CancelBusy) =>
            setCancelling((prev) => {
              const next = new Map(prev);
              if (busy) next.set(job.id, busy);
              else next.delete(job.id);
              return next;
            }),
        });
        setNotice((prev) => bannerAfterClick(prev, outcome));
        // The terminal status of a local job arrives via job:status; reload to be safe.
        if (outcome) await load();
      } catch (e) {
        // An error is an answer too: the older notice does not stand beside it.
        setNotice((prev) => bannerAfterClick(prev, "error"));
        setError(String(e));
      }
    },
    [load],
  );

  const remove = useCallback(
    async (job: Job) => {
      const ok = await confirm(
        `Permanently delete "${job.title}"? This removes the job and its files ` +
          "from disk — it cannot be undone.",
        { title: "Delete job", kind: "warning" },
      );
      if (!ok) return;
      try {
        await invoke("delete_job", { id: job.id });
        await load();
      } catch (e) {
        setError(String(e));
      }
    },
    [load],
  );

  const moveJob = useCallback(
    async (jobId: string, groupId: string | null) => {
      try {
        await invoke("move_job", { jobId, groupId });
        setMovingJobId(null);
        await load();
      } catch (e) {
        setError(String(e));
      }
    },
    [load],
  );

  // "Change target…" (ADR-027 M4d amendment, item 7): the chosen target goes to Rust as it is (`null` =
  // this machine, as `submit_job`'s), which decides everything else. A refusal is shown as its text.
  // The list reloads either way: after a success the row shows the new reasons and the Run slot follows
  // the new `mcp_target`; after a refusal the row or a profile may have changed under the click, and
  // the offered list is read again. Run stays a separate click.
  const retarget = useCallback(
    async (job: Job, target: string | null) => {
      if (retargeting.current) return;
      retargeting.current = true;
      setRetargetingId(job.id);
      try {
        await invoke<RetargetResult>("retarget_mcp_draft", { id: job.id, target });
      } catch (e) {
        setError(String(e));
      } finally {
        retargeting.current = false;
        setRetargetingId(null);
      }
      await load();
    },
    [load],
  );

  // "Move…"'s "New sub-group": the created group joins `groups` at once, so it is in the tree and
  // the pickers even when the move that follows fails (and no reload happens).
  const createMoveSubgroup = useCallback(async (parentId: string, name: string) => {
    const g = await createSubgroup(parentId, name);
    setGroups((prev) => (prev.some((x) => x.id === g.id) ? prev : [...prev, g]));
    return g.id;
  }, []);

  // A project switch (the sidebar's switcher, "＋ New project", deleting the active project): the
  // active project changes and the selection goes to its root ("All jobs" for all projects).
  const switchProject = useCallback(
    (rootId: string | null) => {
      void useActiveProject.getState().setActive(rootId);
      onSelectionChange(rootId === null ? { kind: "all" } : { kind: "group", id: rootId });
    },
    [onSelectionChange],
  );

  // The list is read after the listeners are attached ("listen first, then ask", o16.7) and again on
  // every `job:status` (the queue advances jobs; the event carries no `mcp_state`, so "Claude is
  // submitting" clears only through this reload) and every `groups:changed` (Claude made a group,
  // ADR-027 M4). A registration that fails is shown, not thrown; unmount detaches both.
  useEffect(() => {
    let disposed = false;
    const sub = subscribeJobsReload(tauriBridge, () => void load(), setError);
    void sub.ready.then(() => {
      if (!disposed) void load();
    });
    return () => {
      disposed = true;
      sub.dispose();
    };
  }, [load]);

  // Keep the selection inside what the sidebar shows (`selectionInProject`): with a project active,
  // "All jobs" and a group outside it go to the project's root; with all projects, a group that
  // vanished (deleted elsewhere) goes to "All jobs". Judged only once the group list has answered.
  useEffect(() => {
    if (!groupsLoaded) return;
    const next = selectionInProject(selection, projectRootId, groups);
    const same =
      next.kind === selection.kind &&
      (next.kind !== "group" || (selection.kind === "group" && next.id === selection.id));
    if (!same) onSelectionChange(next);
  }, [selection, groups, groupsLoaded, projectRootId, onSelectionChange]);

  // Compose: the project-scoped group filter FIRST, then the search/status filter (4.7.4).
  const groupJobs = filterJobsInProject(jobs, selection, projectRootId, groups);
  const visibleJobs = filterJobsBySearch(groupJobs, query, statuses);
  const filterActive = query.trim() !== "" || statuses.size > 0;
  // Rows whose title another VISIBLE row shares get their created time beside it (W1-U, C4).
  const duplicateTitles = duplicateTitleRows(visibleJobs);

  // Select-all-visible: adds/removes EXACTLY the currently visible jobs (leaving any selected-
  // but-filtered-out jobs untouched). The header box is checked only when every visible job is
  // already selected.
  const allVisibleSelected =
    visibleJobs.length > 0 && visibleJobs.every((j) => selected.has(j.id));
  const toggleSelectAllVisible = () => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (allVisibleSelected) {
        for (const j of visibleJobs) next.delete(j.id);
      } else {
        for (const j of visibleJobs) next.add(j.id);
      }
      return next;
    });
  };

  // Run the selection export in the chosen copy mode (native folder picker → path toast),
  // mirroring GroupSidebar.runExport. The selection is left intact after a successful export.
  const runSelectionExport = async (mode: CopyMode) => {
    setExportChoosing(false);
    const ids = [...selected];
    try {
      const path = await exportSelection(ids, mode);
      if (path) {
        await message(`Exported ${ids.length} selected job(s) to:\n${path}`, {
          title: "Export complete",
        });
      }
    } catch (e) {
      setError(String(e));
    }
  };

  // "Delete selected": the WHOLE selection (hidden jobs included), planned with the same rowActions
  // and the same remote records the rows' own buttons use; one confirm, then `delete_job` once per
  // deletable job in sequence, then one summary (`bulkDeleteFlow`). Rust still refuses a row that
  // turned live meanwhile — that comes back as a per-job failure in the summary.
  const deleteSelected = async () => {
    if (bulkDeleting.current) return;
    bulkDeleting.current = true;
    setBulkDeletingUi(true);
    setExportChoosing(false);
    try {
      const plan = planBulkDelete(selected, jobs, new Set(visibleJobs.map((j) => j.id)), (id) => remoteHeld.get(id)?.state);
      await bulkDeleteFlow(plan, {
        ask: (text) => confirm(text, { title: "Delete selected jobs", kind: "warning" }),
        notify: async (text, kind) => {
          await message(text, { title: "Delete selected", kind });
        },
        del: async (id) => {
          await invoke("delete_job", { id });
        },
        reload: load,
        setSelection: (update) => setSelected((prev) => update(prev)),
      });
    } catch (e) {
      setError(String(e));
    } finally {
      bulkDeleting.current = false;
      setBulkDeletingUi(false);
    }
  };

  const selectionLabel =
    selection.kind === "all"
      ? "All jobs"
      : selection.kind === "ungrouped"
        ? "No project"
        : (groups.find((g) => g.id === selection.id)?.name ?? "Group");

  return (
    <div className="screen jobs-screen">
      <div className="jobs-layout">
        <GroupSidebar
          groups={groups}
          selection={selection}
          onSelect={onSelectionChange}
          onChanged={load}
          onError={setError}
          projectRootId={projectRootId}
          onSwitchProject={switchProject}
          projectNotice={projectNotice}
          onDismissProjectNotice={() => useActiveProject.getState().dismissNotice()}
          directCounts={directCounts}
        />

        <div className="jobs-main">
          <div
            className="row"
            style={{ justifyContent: "space-between", marginBottom: 14 }}
          >
            <h2 className="section-title" style={{ margin: 0 }}>
              Jobs — <span className="muted">{selectionLabel}</span>
            </h2>
            <div className="row" style={{ gap: 8 }}>
              {/* Selection-export toolbar — only when at least one job is selected. */}
              {selected.size > 0 ? (
                exportChoosing ? (
                  <div className="row" style={{ gap: 8 }}>
                    <span className="muted">Export {selected.size}:</span>
                    <button className="btn btn-sm" onClick={() => runSelectionExport("curated")}>
                      Curated…
                    </button>
                    <button className="btn btn-sm" onClick={() => runSelectionExport("full")}>
                      Full…
                    </button>
                    <button
                      className="icon-btn"
                      title="Cancel"
                      onClick={() => setExportChoosing(false)}
                    >
                      ✕
                    </button>
                  </div>
                ) : (
                  <>
                    <button className="btn btn-sm" onClick={() => setExportChoosing(true)}>
                      Export selected ({selected.size})…
                    </button>
                    <button
                      className="btn btn-sm btn-danger"
                      disabled={bulkDeletingUi}
                      onClick={deleteSelected}
                    >
                      {bulkDeletingUi ? "Deleting…" : `Delete selected (${selected.size})…`}
                    </button>
                    <button className="btn btn-sm" onClick={clearSelection}>
                      Clear selection
                    </button>
                  </>
                )
              ) : null}
              <button className="btn" onClick={load}>
                Refresh
              </button>
            </div>
          </div>

          {/* Search + status filter (4.7.4) — composed over the group filter. */}
          <div className="jobs-filter">
            <input
              className="input jobs-search"
              type="text"
              placeholder="Search title, method or job id…"
              value={query}
              onChange={(e) => setQuery(e.currentTarget.value)}
            />
            <div className="status-chips">
              {STATUS_CHIPS.map((s) => (
                <button
                  key={s}
                  className={"chip" + (statuses.has(s) ? " active" : "")}
                  onClick={() => toggleStatus(s)}
                  title={`Filter by ${s}`}
                >
                  {s}
                </button>
              ))}
            </div>
            {filterActive ? (
              <button className="btn btn-sm" onClick={clearFilter} title="Clear the filter">
                Clear
              </button>
            ) : null}
          </div>

          {error ? <div className="banner err">{error}</div> : null}
          {notice ? (
            <div className="banner warn row" style={{ justifyContent: "space-between" }}>
              <span>{notice}</span>
              <button className="icon-btn" title="Dismiss" onClick={() => setNotice(null)}>
                ✕
              </button>
            </div>
          ) : null}

          {loading ? (
            <div className="empty">Loading…</div>
          ) : visibleJobs.length === 0 ? (
            <div className="empty">
              {jobs.length === 0
                ? "No jobs yet — create one from “New Job”."
                : groupJobs.length === 0
                  ? selection.kind === "ungrouped"
                    ? "No jobs without a project."
                    : "No jobs in this group."
                  : "No jobs match this filter."}
            </div>
          ) : (
            <table className="jobs-table">
              <thead>
                <tr>
                  <th style={{ width: 28 }}>
                    <input
                      type="checkbox"
                      checked={allVisibleSelected}
                      onChange={toggleSelectAllVisible}
                      title="Select all visible"
                    />
                  </th>
                  <th>Title</th>
                  <th>Status</th>
                  <th style={{ textAlign: "right" }}>Energy (Eh)</th>
                  <th style={{ textAlign: "right" }}>Time</th>
                  <th>Created</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {visibleJobs.map((job) => (
                  <tr
                    key={job.id}
                    className="clickable"
                    onClick={() => onOpenDetail(job.id, false)}
                  >
                    <td onClick={(e) => e.stopPropagation()}>
                      <input
                        type="checkbox"
                        checked={selected.has(job.id)}
                        onChange={() => toggleSelected(job.id)}
                        onClick={(e) => e.stopPropagation()}
                        title="Select for export"
                      />
                    </td>
                    <td>
                      <div className="job-title-cell">
                        <CopyId id={job.id} />
                        <InlineRename
                          value={job.title}
                          onCommit={async (title) => {
                            try {
                              await invoke<Job>("rename_job", { id: job.id, title });
                              await load();
                            } catch (e) {
                              setError(String(e));
                            }
                          }}
                        />
                        {duplicateTitles.has(job.id) ? (
                          <span className="job-title-created muted mono" title="Another job here has the same title">
                            {withoutSeconds(formatLaptopUtc(job.created_at))}
                          </span>
                        ) : null}
                      </div>
                    </td>
                    <td>
                      {job.status === "queued" && queuePaused ? (
                        <span className="badge queued" title="Queue is paused">
                          queued (paused)
                        </span>
                      ) : (
                        <span className={`badge ${job.status}`}>{job.status}</span>
                      )}
                      <RemoteJobBadges job={job} record={remoteHeld.get(job.id)?.state} />
                      <ClaudeBadge job={job} />
                      <RowReason job={job} />
                    </td>
                    <td className="mono" style={{ textAlign: "right" }}>
                      {formatEnergy(job.energy)}
                    </td>
                    <td className="mono" style={{ textAlign: "right" }}>
                      {formatWallTime(job.wall_time)}
                    </td>
                    <td className="mono">{formatLaptopUtc(job.created_at)}</td>
                    <td style={{ textAlign: "right" }}>
                      <div
                        className="row"
                        style={{ gap: 8, justifyContent: "flex-end" }}
                      >
                        {(() => {
                          // The row's actions (o22.14.8): a live job offers its cancel family only
                          // (never Delete — Rust refuses it): Cancel, Retry cancel or Undo cancel,
                          // each labelled by its offer; a terminal row opens or is deleted.
                          const actions = rowActions(job, remoteHeld.get(job.id)?.state);
                          const terminal = actions.some((a) => a.action === "delete");
                          // A draft Claude is still submitting: a disabled "Claude is submitting" in
                          // Run's place and no Delete (ADR-027 M4 item 6); `rowActions` decides.
                          const claudeSubmitting = actions.some((a) => a.action === "submitting");
                          // A draft's Run slot (`runSlot`): a user draft runs here; a Claude draft
                          // runs only on its stored target, or offers a note / a
                          // disabled Run (ADR-027 M4c item 3). Drawn only where `rowActions` offers
                          // a Run, so "submitting" has one decider.
                          const slot = actions.some((a) => a.action === "run") ? runSlot(job, profiles) : null;
                          // The run targets Anton may move a Claude draft to (`retargetOptions`, M4d
                          // item 7): empty for anything Rust would refuse, so nothing is drawn.
                          const retargets = retargetOptions(job, profiles);
                          // A terminal row a crash left flagged: Open stays, Delete is a muted note.
                          const deleteHeld = actions.some((a) => a.action === "delete_held");
                          return (
                            <>
                              <CancelButtons
                                actions={actions}
                                busy={cancelling.get(job.id) ?? null}
                                onAction={(action) => cancelFamily(job, action)}
                                stopPropagation
                              />
                              {terminal || deleteHeld ? (
                                // Terminal states: the primary action + Delete (or its held-back note).
                                <>
                                  {slot !== null ? (
                                    <DraftRunSlot
                                      slot={slot}
                                      onRun={(target) => onOpenDetail(job.id, true, target)}
                                    />
                                  ) : (
                                    <button
                                      className="btn btn-sm"
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        onOpenDetail(job.id, false);
                                      }}
                                    >
                                      Open
                                    </button>
                                  )}
                                  <RetargetSelect
                                    options={retargets}
                                    busy={retargetingId !== null}
                                    onPick={(target) => void retarget(job, target)}
                                  />
                                  {terminal ? (
                                    <button
                                      className="btn btn-sm btn-danger"
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        remove(job);
                                      }}
                                    >
                                      Delete
                                    </button>
                                  ) : (
                                    <DeleteHeldNote />
                                  )}
                                </>
                              ) : null}
                              {claudeSubmitting ? (
                                <span onClick={(e) => e.stopPropagation()}>
                                  <SubmittingButton />
                                </span>
                              ) : null}
                            </>
                          );
                        })()}

                        {/* Move to… — a job can be (re)grouped in any run state; it
                            is pure metadata (no cycle concern for a job). */}
                        {movingJobId === job.id ? (
                          // The destination picker (ADR-030 §2), opened at once on the job's
                          // current group; a pick moves it, Esc / a click outside cancels.
                          <span onClick={(e) => e.stopPropagation()}>
                            <GroupPicker
                              compact
                              autoOpen
                              groups={groups}
                              value={job.group_id}
                              aria-label={`Move “${job.title}” to a group`}
                              sidebarGroupId={selection.kind === "group" ? selection.id : null}
                              projectRootId={projectRootId}
                              onChange={(g) => moveJob(job.id, g)}
                              onDismiss={() => setMovingJobId(null)}
                              onCreateSubgroup={createMoveSubgroup}
                            />
                          </span>
                        ) : (
                          <button
                            className="btn btn-sm"
                            title="Move to a group"
                            onClick={(e) => {
                              e.stopPropagation();
                              setMovingJobId(job.id);
                            }}
                          >
                            Move…
                          </button>
                        )}
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </div>
  );
}
