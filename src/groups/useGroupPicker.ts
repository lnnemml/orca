import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import type { Group, Job } from "../types";
import { resolveGroupAssignment, shouldRecordRecent } from "./destination";
import { loadRecentDestinations, rememberDestination } from "./recent-destinations";
import { useActiveProjectRootId } from "./active-project";
import { readGroupsOnly, useGroupListReload } from "./group-list-reload";

/** Create a group under `parentId` (the picker's "New sub-group in «…»…"); the caller adds the
 *  returned group to its list. */
export function createSubgroup(parentId: string, name: string): Promise<Group> {
  return invoke<Group>("create_group", { name, parentId });
}

/**
 * Fetch a source job's current `group_id` — the **seed** for a derived-child destination
 * picker (Phase 4.7 unit 2b). `null` while loading, on error, or for a `null` jobId; the
 * picker then shows "(ungrouped)" until the real value arrives (the follow-until-touched sync
 * in {@link useGroupPicker} re-seeds it). Used by the three sites that hold only the source
 * job's id (Scan / NEB / Connectivity); JobDetailScreen already holds `job.group_id` and
 * passes it straight to {@link useGroupPicker}.
 */
export function useJobGroupId(jobId: string | null): string | null {
  const [groupId, setGroupId] = useState<string | null>(null);
  useEffect(() => {
    if (jobId == null) {
      setGroupId(null);
      return;
    }
    let live = true;
    invoke<Job>("get_job", { id: jobId })
      .then((j) => {
        if (live) setGroupId(j.group_id);
      })
      .catch(() => {
        if (live) setGroupId(null);
      });
    return () => {
      live = false;
    };
  }, [jobId]);
  return groupId;
}

export interface GroupPickerState {
  groups: Group[];
  pickedGroupId: string | null;
  /** The source job's group: the default, and the picker's suggestion #1. */
  sourceGroupId: string | null;
  /** The last-used destinations (the picker's other suggestions). */
  recent: string[];
  /** The verified active project's root (`<GroupPicker projectRootId>`); `null` = all projects. */
  projectRootId: string | null;
  /** Wire straight into `<GroupPicker onChange>`. Marks the picker touched. */
  onChange: (groupId: string | null) => void;
  /** Wire into `<GroupPicker onCreateSubgroup>`: `create_group`, added to `groups`. */
  onCreateSubgroup: (parentId: string, name: string) => Promise<string>;
  /** After a child is created, move it into the picked group per `resolveGroupAssignment`:
   *  a no-op when untouched + the seed is ungrouped (leaves Unit-1's Rust source-group
   *  default); the picked value otherwise, including an explicit "No group" (null). Once the
   *  move succeeded, a TOUCHED pick is remembered as last-used (`shouldRecordRecent`, site
   *  "derived": the untouched source group is a rule, not a choice). Safe to call for EACH child
   *  of a multi-child action (Connectivity's forward+backward, the reopt fan-out) — one picker
   *  state, applied to all; recording the same id twice changes nothing. */
  assignPicked: (jobId: string) => Promise<void>;
}

/**
 * The derived-child destination-group picker (ADR-030 §2), **defaulting to THIS panel's SOURCE
 * job's group** — never the sidebar group. Composes the pure {@link resolveGroupAssignment} +
 * `move_job` and {@link shouldRecordRecent}; the hook itself is thin glue (like
 * `useContainerWidth`).
 *
 * `seedGroupId` = the source's `group_id` (the default). The picker **FOLLOWS the seed until
 * the user touches it** (so a seed that arrives after an async {@link useJobGroupId} fetch
 * still lands), then an explicit pick **WINS** — including "(ungrouped)".
 */
export function useGroupPicker(seedGroupId: string | null): GroupPickerState {
  const [groups, setGroups] = useState<Group[]>([]);
  const [recent, setRecent] = useState<string[]>([]);
  const [pickedGroupId, setPickedGroupId] = useState<string | null>(seedGroupId);
  const [groupTouched, setGroupTouched] = useState(false);
  const projectRootId = useActiveProjectRootId();
  // The list is read on mount and again on every `groups:changed` (the agent renamed or moved a
  // group: the closed picker's path follows). A failed read keeps the previous list; only the latest
  // read applies; every read judges the active project (ADR-027 B7 item 9, ADR-030 §1). The pick is
  // an id and is kept; no revalidation here — the agent deletes no group.
  const reloadGroups = useGroupListReload(readGroupsOnly, setGroups);
  useEffect(() => {
    void loadRecentDestinations().then(setRecent);
  }, []);
  useEffect(() => {
    if (!groupTouched) setPickedGroupId(seedGroupId);
  }, [seedGroupId, groupTouched]);
  const onChange = useCallback((groupId: string | null) => {
    setGroupTouched(true);
    setPickedGroupId(groupId);
  }, []);
  // The new group shows at once (appended); then a fresh read confirms it. The read supersedes any
  // read already in flight, whose list was asked before the create and would drop the new group.
  const onCreateSubgroup = useCallback(
    async (parentId: string, name: string) => {
      const g = await createSubgroup(parentId, name);
      setGroups((prev) => (prev.some((x) => x.id === g.id) ? prev : [...prev, g]));
      reloadGroups();
      return g.id;
    },
    [reloadGroups],
  );
  const assignPicked = useCallback(
    async (jobId: string) => {
      const decision = resolveGroupAssignment(groupTouched, pickedGroupId);
      if (!decision.assign) return;
      await invoke("move_job", { jobId, groupId: decision.groupId });
      const groupId = decision.groupId;
      if (groupId !== null && shouldRecordRecent({ site: "derived", touched: groupTouched, groupId })) {
        setRecent(await rememberDestination(groupId));
      }
    },
    [groupTouched, pickedGroupId],
  );
  return {
    groups,
    pickedGroupId,
    sourceGroupId: seedGroupId,
    recent,
    projectRootId,
    onChange,
    onCreateSubgroup,
    assignPicked,
  };
}
