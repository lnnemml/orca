//! Pure tree + filter logic for job groups (Phase 4.7.3, ADR-019).
//!
//! No React, no `invoke` — just data → data, so it is unit-testable in isolation.
//! The group tree is an **adjacency list** (`Group.parent_id`); this module turns it
//! into a nested render tree and derives the two subtree-dependent behaviours that MUST
//! agree: the **deep jobs filter** (a selected group shows jobs in it OR any descendant)
//! and the **Move-to exclusion** (a group may never be moved under itself or a
//! descendant). Both derive from the same `descendantGroupIds` — one subtree walk, reused.

import type { Group } from "../types";

/** Anything filed in the group tree — a job or a library molecule (ADR-030 §5): one nullable
 * `group_id`, `null` = no project. The filters below take any such item. */
export interface Filed {
  group_id: string | null;
}

/** One node of the nested render tree. */
export interface GroupNode {
  group: Group;
  children: GroupNode[];
}

/** The active selection driving the Jobs view. A single source of truth (lifted to
 * `App`): it is the deep filter of the Jobs table and a labelled suggestion in the destination
 * pickers ("open in the sidebar") — never a create's default destination (ADR-030 §2). */
export type GroupSelection =
  | { kind: "all" }
  | { kind: "ungrouped" }
  | { kind: "group"; id: string };

/** Deterministic sort: by name (locale-aware), then created_at, then id (a total
 * order so the render is stable regardless of input order). Exported so the destination
 * picker (`destination.ts`) orders path segments by the very same comparator. */
export function compareGroups(a: Group, b: Group): number {
  return (
    a.name.localeCompare(b.name) ||
    a.created_at.localeCompare(b.created_at) ||
    a.id.localeCompare(b.id)
  );
}

/**
 * Flat `Group[]` (adjacency list) → nested `GroupNode[]` (roots first, each with its
 * children). **Orphan defense:** a group whose `parent_id` points at a non-existent
 * group is treated as a ROOT, so nothing vanishes from the tree on bad data. Children
 * at every level are sorted by {@link compareGroups}.
 */
export function buildGroupTree(groups: Group[]): GroupNode[] {
  const byId = new Map<string, Group>(groups.map((g) => [g.id, g]));
  const nodes = new Map<string, GroupNode>(
    groups.map((g) => [g.id, { group: g, children: [] }]),
  );
  const roots: GroupNode[] = [];

  for (const g of groups) {
    const node = nodes.get(g.id)!;
    // A group is a root if it has no parent OR its parent_id dangles (orphan defense).
    if (g.parent_id !== null && byId.has(g.parent_id)) {
      nodes.get(g.parent_id)!.children.push(node);
    } else {
      roots.push(node);
    }
  }

  const sortRec = (list: GroupNode[]): GroupNode[] => {
    list.sort((a, b) => compareGroups(a.group, b.group));
    for (const n of list) sortRec(n.children);
    return list;
  };
  return sortRec(roots);
}

/**
 * `rootId` plus every group beneath it (transitively). **Cycle-safe**: a `visited` set
 * guarantees termination even if the data contains a cycle (the backend prevents them,
 * but the UI must never hang). The returned set always contains `rootId` itself.
 */
export function descendantGroupIds(groups: Group[], rootId: string): Set<string> {
  // Index children by parent for an O(n) walk.
  const childrenOf = new Map<string, string[]>();
  for (const g of groups) {
    if (g.parent_id !== null) {
      const list = childrenOf.get(g.parent_id) ?? [];
      list.push(g.id);
      childrenOf.set(g.parent_id, list);
    }
  }
  const out = new Set<string>();
  const stack = [rootId];
  while (stack.length > 0) {
    const id = stack.pop()!;
    if (out.has(id)) continue; // cycle-safe
    out.add(id);
    for (const child of childrenOf.get(id) ?? []) stack.push(child);
  }
  return out;
}

/**
 * The items (jobs or molecules) a selection shows. `"all"` → every item; `"ungrouped"` →
 * `group_id == null`; `"group"` → items whose `group_id` is in the **deep** subtree set of the
 * selected group (the group OR any descendant). Order is preserved (the caller sorts once,
 * upstream).
 */
export function filterByGroup<T extends Filed>(
  items: T[],
  sel: GroupSelection,
  groups: Group[],
): T[] {
  switch (sel.kind) {
    case "all":
      return items;
    case "ungrouped":
      return items.filter((it) => it.group_id === null);
    case "group": {
      const ids = descendantGroupIds(groups, sel.id);
      return items.filter((it) => it.group_id !== null && ids.has(it.group_id));
    }
  }
}

/** {@link filterByGroup} under the Jobs table's name. */
export const filterJobsByGroup = filterByGroup;

/**
 * Valid targets for **moving a group**: every group EXCEPT `movingGroupId` and its
 * descendants — so the Move-to picker can never offer a target that would create a
 * cycle (the backend `move_group` would reject it; the UI just doesn't present it).
 * Sorted by {@link compareGroups}. (Moving to root — `null` — is offered by the UI
 * separately, not in this list.)
 */
export function moveTargetsFor(groups: Group[], movingGroupId: string): Group[] {
  const excluded = descendantGroupIds(groups, movingGroupId);
  return groups.filter((g) => !excluded.has(g.id)).sort(compareGroups);
}

/** What the sidebar's name filter shows. */
export interface GroupTreeFilter {
  /** Groups to render: every group whose name matches, plus all of its ancestors. */
  visible: Set<string>;
  /** Groups to render EXPANDED (the user's collapse state is overridden for these only): the
   * ancestors of a match, so the match is reachable. A match is not expanded by this — its
   * children are shown only if they match too. */
  expand: Set<string>;
}

/**
 * The sidebar name filter. `null` for an empty / whitespace-only query — "no filter", the caller
 * renders the whole tree with the user's own collapse state. Otherwise a group matches iff its
 * name contains the query (case-insensitive substring, like job search). A query nothing matches
 * returns EMPTY sets (nothing visible), which is not the same as `null`. Ancestors are found along
 * `parent_id`; an orphan (dangling parent) ends the walk, and a cycle cannot loop it.
 */
export function filterGroupTree(groups: Group[], query: string): GroupTreeFilter | null {
  const q = query.trim().toLowerCase();
  if (q === "") return null;

  const byId = new Map<string, Group>(groups.map((g) => [g.id, g]));
  const visible = new Set<string>();
  const expand = new Set<string>();
  for (const g of groups) {
    if (!g.name.toLowerCase().includes(q)) continue;
    visible.add(g.id);
    const seen = new Set<string>([g.id]);
    let parent = g.parent_id !== null ? byId.get(g.parent_id) : undefined;
    while (parent !== undefined && !seen.has(parent.id)) {
      seen.add(parent.id);
      visible.add(parent.id);
      expand.add(parent.id);
      parent = parent.parent_id !== null ? byId.get(parent.parent_id) : undefined;
    }
  }
  return { visible, expand };
}

/** The groups that have at least one child in `groups` — what "collapse all" collapses (a leaf has
 * nothing to collapse). A dangling `parent_id` does not make its target a parent. */
export function collapsibleGroupIds(groups: Group[]): Set<string> {
  const ids = new Set(groups.map((g) => g.id));
  const out = new Set<string>();
  for (const g of groups) {
    if (g.parent_id !== null && ids.has(g.parent_id)) out.add(g.parent_id);
  }
  return out;
}
