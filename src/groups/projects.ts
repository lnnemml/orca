//! Pure cores of projects (ADR-030 §1, unit U2).
//!
//! A **project is a root group** (§1): no schema, no new entity. This module holds the rules that
//! make "the active project" safe — the stale-id fallback, the scoped selection and job filter, the
//! parent of a new group, the delete-a-project confirmation. No React, no `invoke`, no store, no
//! settings I/O — data → data. The store over them is `active-project.ts` (the only scoping root is
//! its `verifiedRootId`); the switcher, the sidebar, the Jobs screen and the pickers consume them.
//!
//! There is ONE definition of "root" in the codebase: a group whose `groupPath` has length 1 (an
//! orphan — a dangling `parent_id` — is a root, exactly as `projectRootOf` and `buildGroupTree`
//! have it). Nothing here tests `parent_id === null`.

import type { Group, Job } from "../types";
import { formatGroupPath, groupPath } from "./destination";
import {
  compareGroups,
  descendantGroupIds,
  filterJobsByGroup,
  type GroupSelection,
} from "./tree";

/** `settings` key holding the active project's root group id; absent or `""` = all projects. */
export const ACTIVE_PROJECT_KEY = "active_project";

/** The most child-group names the delete-a-project confirmation lists before "…and K more". */
const CONFIRM_LIST_CAP = 10;

// ── roots ──────────────────────────────────────────────────────────────────────────────────────

/** True iff `id` is in `groups` and is a root: its parent chain has length 1 (orphan parent = root,
 * cycle-safe — both from `groupPath`). An unknown id is not a root. */
export function isProjectRoot(groups: Group[], id: string): boolean {
  return groupPath(groups, id).length === 1;
}

/** Every project (root group), ordered by `compareGroups` — the switcher's options. */
export function projectRoots(groups: Group[]): Group[] {
  return groups.filter((g) => isProjectRoot(groups, g.id)).sort(compareGroups);
}

// ── the stale active-project fallback ──────────────────────────────────────────────────────────

/**
 * A group list as the caller knows it. Structurally the `ListResult<Group>` of `new-job-draft.ts`
 * (a `ListResult` is assignable to this), restated here so `groups/` does not import from
 * `screens/`. `ok: false` covers "not loaded yet" and "the load failed" alike: in neither case is
 * there anything to judge a stored id against.
 */
export type GroupListState = { ok: true; items: readonly Group[] } | { ok: false };

/** Why a stored active project no longer resolves. */
export type StaleProject =
  | { kind: "deleted" }
  | {
      kind: "not-a-root";
      /** The group's own name. */
      name: string;
      /** The path of the group it now sits inside (its parents, root first), formatted. */
      inside: string;
    };

/**
 * What the stored `active_project` means once the group list is known.
 *
 * - `all` — absent or `""`: all projects, the state of a first launch. Not stale.
 * - `project` — the list loaded and `rootId` is a root in it.
 * - `stale` — the list loaded and the id is not a root: effectively all projects, with a notice
 *   (`projectNotice`) saying why. Never another project, never a fabricated one.
 * - `unverified` — the list did NOT load: the stored id is kept exactly as it was and is never
 *   judged. A transient failure must not wipe a valid setting (ADR-026 item 9, `listLoaded`).
 *   The type is distinct from `project` so a caller cannot mistake an unchecked id for a
 *   verified root.
 */
export type ActiveProject =
  | { status: "all" }
  | { status: "project"; rootId: string }
  | { status: "stale"; stale: StaleProject }
  | { status: "unverified"; storedId: string };

/** Resolve the stored `active_project` against the group list (see {@link ActiveProject}). */
export function resolveActiveProject(
  stored: string | undefined,
  list: GroupListState,
): ActiveProject {
  if (stored === undefined || stored === "") return { status: "all" };
  if (!list.ok) return { status: "unverified", storedId: stored };

  const groups = [...list.items];
  const path = groupPath(groups, stored);
  if (path.length === 0) return { status: "stale", stale: { kind: "deleted" } };
  if (path.length === 1) return { status: "project", rootId: stored };
  return {
    status: "stale",
    stale: {
      kind: "not-a-root",
      name: path[path.length - 1].name,
      inside: formatGroupPath(path.slice(0, -1)),
    },
  };
}

/** The user-facing sentence for a stale active project. */
export function projectNotice(stale: StaleProject): string {
  switch (stale.kind) {
    case "deleted":
      return "The active project no longer exists — showing all projects.";
    case "not-a-root":
      return (
        `«${stale.name}» is no longer a project (it is now inside ‹${stale.inside}›) — ` +
        "showing all projects."
      );
  }
}

// ── the scoped selection and the job filter ────────────────────────────────────────────────────

/**
 * The selection to show under the active project `rootId` (`null` = all projects).
 *
 * - **Project active** (and `rootId` is a root in `groups`): `all` → the root (the project's deep filter —
 *   "All jobs in this project" is the root row, ADR-030 U2 §1); a group outside the root's subtree
 *   → the root; a group inside it and `ungrouped` ("No project": `group_id NULL`, whatever project
 *   is active) are unchanged.
 * - **All projects**: a group no longer in `groups` → `all` (today's guard); anything else unchanged.
 * - A `rootId` that is not a **root** in `groups` (`isProjectRoot`: absent because the list is
 *   unloaded or the id is stale, or present but now a child folder) scopes nothing: it is the
 *   all-projects case. A project is never invented from an id the list does not show as a root.
 */
export function selectionInProject(
  sel: GroupSelection,
  rootId: string | null,
  groups: Group[],
): GroupSelection {
  if (rootId !== null && isProjectRoot(groups, rootId)) {
    const root: GroupSelection = { kind: "group", id: rootId };
    if (sel.kind === "all") return root;
    if (sel.kind === "group" && !descendantGroupIds(groups, rootId).has(sel.id)) return root;
    return sel;
  }
  if (sel.kind === "group" && !groups.some((g) => g.id === sel.id)) return { kind: "all" };
  return sel;
}

/**
 * The jobs the Jobs table shows: `filterJobsByGroup` over the scoped selection — the existing
 * deep filter, not a second one. Root selected → that project's whole subtree only (no other
 * project's jobs, no `group_id NULL`); `ungrouped` → the NULL jobs whatever project is active.
 */
export function filterJobsInProject(
  jobs: Job[],
  sel: GroupSelection,
  rootId: string | null,
  groups: Group[],
): Job[] {
  return filterJobsByGroup(jobs, selectionInProject(sel, rootId, groups), groups);
}

/**
 * The parent of a group created from the sidebar's "New group": the selected group; otherwise the
 * active project's root; otherwise `null` — a new root, i.e. a new project.
 */
export function newGroupParent(sel: GroupSelection, rootId: string | null): string | null {
  return sel.kind === "group" ? sel.id : rootId;
}

// ── the delete confirmation ────────────────────────────────────────────────────────────────────

const plural = (n: number, one: string, many: string): string => (n === 1 ? one : many);

/**
 * The confirmation shown before `delete_group`. A **non-root** keeps today's text. A **root** (a
 * project) names the project, lists the child groups that will become projects (ADR-019 Decision 3
 * promotion, unchanged — this is only the copy), says the jobs filed directly in it go to
 * "No project", and that no job is deleted. `directJobCount` = jobs with `group_id` = this group.
 */
export function deleteGroupConfirmation(
  groups: Group[],
  group: Group,
  directJobCount: number,
): { title: string; message: string } {
  if (!isProjectRoot(groups, group.id)) {
    return {
      title: "Delete group",
      message:
        `Delete "${group.name}"? Its sub-groups and jobs move up to the parent — ` +
        "no job is deleted.",
    };
  }

  const children = groups.filter((g) => g.parent_id === group.id).sort(compareGroups);
  const n = children.length;
  const m = directJobCount;
  const parts: string[] = [`Delete the project "${group.name}"?`];

  if (n > 0) {
    const names = children.slice(0, CONFIRM_LIST_CAP).map((c) => `“${c.name}”`);
    const rest = n - names.length;
    const list = names.join(", ") + (rest > 0 ? `, …and ${rest} more` : "");
    parts.push(
      `Its ${n} child ${plural(n, "group becomes a project", "groups become projects")}: ${list}.`,
    );
  } else {
    parts.push("It has no child groups.");
  }
  parts.push(
    m > 0
      ? `The ${m} ${plural(m, "job", "jobs")} filed directly in it ${plural(m, "goes", "go")} to "No project".`
      : "No jobs are filed directly in it.",
  );
  parts.push("No job is deleted.");
  return { title: "Delete project", message: parts.join(" ") };
}
