//! Pure cores of the destination picker (ADR-030 §2, unit U1 Part A).
//!
//! No React, no `invoke`, no store, no settings I/O — data → data, so the rules that stop a job
//! being filed blind into one of sixteen identically named leaves are unit-testable here. Part B
//! wires them into `<GroupPicker>`. The group tree is the same adjacency list as `tree.ts`
//! (`Group.parent_id`); the orphan / cycle defenses are the same too: a dangling parent makes a
//! group a root, and a `visited` set guarantees termination on bad data.

import type { Group } from "../types";
import { compareGroups } from "./tree";

/** Where the picker is opened — what decides its default (ADR-030 §2 table). */
export type DestinationContext = "blank" | "molecule" | "conformer" | "iteration" | "neb";

/** `settings` key holding the JSON array of recently used group ids, newest first. */
export const RECENT_DESTINATIONS_KEY = "recent_group_destinations";
/** The global cap on the recent list (a project unused for 50 creates elsewhere loses its history). */
export const RECENT_CAP = 50;
/** How many recents the empty-query suggestions show. */
const SUGGESTED_RECENT_MAX = 5;
/** Separator of the displayed path. */
const PATH_SEPARATOR = " › ";

// ── paths ──────────────────────────────────────────────────────────────────────────────────────

/** Root → … → the group, walking `parent_id` through an index built once by the caller. */
function pathFrom(byId: Map<string, Group>, id: string): Group[] {
  const out: Group[] = [];
  const seen = new Set<string>(); // cycle-safe
  let cur = byId.get(id);
  while (cur !== undefined && !seen.has(cur.id)) {
    seen.add(cur.id);
    out.push(cur);
    // A dangling parent_id ends the walk: the group is treated as a root (orphan defense).
    cur = cur.parent_id !== null ? byId.get(cur.parent_id) : undefined;
  }
  return out.reverse();
}

function indexById(groups: Group[]): Map<string, Group> {
  return new Map(groups.map((g) => [g.id, g]));
}

/**
 * The chain root → … → `id` (the group itself last). An orphan (dangling `parent_id`) is a root;
 * a cycle cannot loop the walk; an unknown id gives `[]`.
 */
export function groupPath(groups: Group[], id: string): Group[] {
  return pathFrom(indexById(groups), id);
}

/**
 * The path as one string, `Етап 4 › Крок 2 › 03 TS C–C`. **Never the leaf alone** when there are
 * ancestors: a duplicate leaf name is disambiguated by its parents, always (ADR-030 §2.1).
 */
export function formatGroupPath(path: Group[]): string {
  return path.map((g) => g.name).join(PATH_SEPARATOR);
}

/** The root of `id`'s parent chain — its project (ADR-030 §1) — or `null` for an unknown id. */
export function projectRootOf(groups: Group[], id: string): string | null {
  return groupPath(groups, id)[0]?.id ?? null;
}

/** The number of direct sub-groups of `id`: what the "has sub-groups" warning and the result
 * ordering count (ADR-030 §2.2, §2.4). */
export function childCount(groups: Group[], id: string): number {
  return groups.filter((g) => g.parent_id === id).length;
}

// ── search ─────────────────────────────────────────────────────────────────────────────────────

/**
 * The search form of a string: Unicode NFKC, then lower case (ADR-030 §2.2, Anton 2026-12-07).
 * NFKC folds the compatibility characters a name is typed with into the ones a keyboard gives —
 * `K⁺` → `K+`, `(DMF)ₙ` → `(DMF)n` — and composes a decomposed `й` (NFD) into the precomposed one
 * (NFC), so the same-looking text matches. Only the comparison uses it; the displayed name is untouched.
 */
function searchForm(s: string): string {
  return s.normalize("NFKC").toLowerCase();
}

/**
 * The ordered-token path match (ADR-030 §2.2). The query is split on whitespace; an empty query
 * matches everything. Each token is a substring of some segment — both compared in their
 * {@link searchForm} (NFKC + case-insensitive) — and the segment indices are **non-decreasing** in
 * token order (two tokens may share a segment, in any position, overlapping). Greedy left-to-right
 * — each token takes the first segment at or after the previous token's — is exact for this rule,
 * so no backtracking is needed.
 */
export function matchesPathQuery(segments: string[], query: string): boolean {
  const tokens = searchForm(query).split(/\s+/).filter((t) => t !== "");
  const lowered = segments.map(searchForm);
  let from = 0;
  for (const token of tokens) {
    let hit = -1;
    for (let i = from; i < lowered.length; i++) {
      if (lowered[i].includes(token)) {
        hit = i;
        break;
      }
    }
    if (hit === -1) return false;
    from = hit; // the same segment stays allowed for the next token
  }
  return true;
}

/** One search result: the group, its full path, and its number of direct sub-groups. */
export interface DestinationResult {
  group: Group;
  path: Group[];
  childCount: number;
}

/** Segment-by-segment order of two paths by the tree's own comparator; a prefix sorts first. */
function comparePaths(a: Group[], b: Group[]): number {
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i++) {
    const c = compareGroups(a[i], b[i]);
    if (c !== 0) return c;
  }
  return a.length - b.length;
}

/** How {@link searchGroupsByPath} orders its results: `"leaves-first"` (the default — filing a job)
 * or `"tree"` (a parent right before its descendants — moving a group, where a parent is the target). */
export type DestinationOrder = "leaves-first" | "tree";

/**
 * Groups whose path matches `query` ({@link matchesPathQuery} over the segment names). With a
 * non-null `projectRootId` only groups beneath that root are kept (the active project; `null` =
 * every group, the pre-U2 state or the "search all projects" toggle). Order, by `opts.order`:
 *
 * - `"leaves-first"` (default): childless groups before groups with children — a job is meant to
 *   sit in a leaf — then by path, segment by segment;
 * - `"tree"`: by path alone, so a parent comes immediately before its descendants (moving a group
 *   targets a parent, which leaves-first would bury after every leaf).
 *
 * Deterministic: `compareGroups` is a total order down to the id.
 */
export function searchGroupsByPath(
  groups: Group[],
  query: string,
  opts: { projectRootId: string | null; order?: DestinationOrder },
): DestinationResult[] {
  const byId = indexById(groups);
  const counts = new Map<string, number>();
  for (const g of groups) {
    if (g.parent_id !== null) counts.set(g.parent_id, (counts.get(g.parent_id) ?? 0) + 1);
  }
  const out: DestinationResult[] = [];
  for (const group of groups) {
    const path = pathFrom(byId, group.id);
    if (opts.projectRootId !== null && path[0]?.id !== opts.projectRootId) continue;
    if (!matchesPathQuery(path.map((p) => p.name), query)) continue;
    out.push({ group, path, childCount: counts.get(group.id) ?? 0 });
  }
  const leavesFirst = (opts.order ?? "leaves-first") === "leaves-first";
  return out.sort(
    (a, b) =>
      (leavesFirst ? Number(a.childCount > 0) - Number(b.childCount > 0) : 0) ||
      comparePaths(a.path, b.path),
  );
}

// ── recents ────────────────────────────────────────────────────────────────────────────────────

/** The stored JSON → a list of ids. Anything but an array of strings is dropped, never thrown. */
export function parseRecent(raw: string | undefined | null): string[] {
  if (raw === undefined || raw === null || raw === "") return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  return parsed.filter((x): x is string => typeof x === "string");
}

/** `id` becomes the newest entry: prepended, de-duplicated, capped at {@link RECENT_CAP}. */
export function recordRecent(list: string[], id: string): string[] {
  return [id, ...list.filter((x) => x !== id)].slice(0, RECENT_CAP);
}

/** The recents whose group still exists (a deleted group is dropped on read). */
export function liveRecent(list: string[], groups: Group[]): string[] {
  const ids = new Set(groups.map((g) => g.id));
  return list.filter((id) => ids.has(id));
}

/** The live recents beneath `rootId`; `null` = no project filter (every live recent). */
export function recentInProject(list: string[], groups: Group[], rootId: string | null): string[] {
  const live = liveRecent(list, groups);
  if (rootId === null) return live;
  const byId = indexById(groups);
  return live.filter((id) => pathFrom(byId, id)[0]?.id === rootId);
}

/** The list as the `settings` value. */
export function serializeRecent(list: string[]): string {
  return JSON.stringify(list);
}

// ── defaults, suggestions, recording ───────────────────────────────────────────────────────────

export interface DefaultDestinationInput {
  context: DestinationContext;
  /** The iterated job's group (context `iteration`). */
  iterationGroupId?: string | null;
  /** The NEB reactant's group (context `neb`; display only — an untouched NEB create never moves). */
  nebReactantGroupId?: string | null;
  recent: string[];
  groups: Group[];
  /** The active project's root; `null` = all projects (the first-launch state). */
  activeProjectRootId: string | null;
}

/**
 * What the picker holds before the user touches it (ADR-030 §2 table). Every tier is checked
 * against the loaded `groups` and falls through to the next when its group no longer exists
 * (the iterated job's group may have been deleted after the seed, like a recent entry):
 *
 * - `iteration` → the iterated job's group; gone → the blank tiers;
 * - `neb` → **exactly what Rust will stamp, with no fall-through**: the reactant's group if it is in
 *   `groups`, else `null` ("No group"). `create_neb_job` copies the reactant's current `group_id`,
 *   which is already NULL for an ungrouped reactant or a deleted group — a last-used default would
 *   show a destination the NEB job never lands in (orchestrator, 2026-12-07);
 * - blank / molecule / conformer → the first live recent in the active project → the active project
 *   root → the first live recent anywhere → `null` (no group).
 */
export function resolveDefaultDestination(input: DefaultDestinationInput): string | null {
  const { context, recent, groups, activeProjectRootId } = input;
  const exists = (id: string | null | undefined): id is string =>
    id != null && groups.some((g) => g.id === id);

  if (context === "iteration" && exists(input.iterationGroupId)) return input.iterationGroupId;
  if (context === "neb") return exists(input.nebReactantGroupId) ? input.nebReactantGroupId : null;

  const inProject = recentInProject(recent, groups, activeProjectRootId)[0];
  if (inProject !== undefined) return inProject;
  if (activeProjectRootId !== null && exists(activeProjectRootId)) return activeProjectRootId;
  return liveRecent(recent, groups)[0] ?? null;
}

/** Why a destination is suggested (shown beside it in the empty-query view). `source` = the group of
 * the job this one comes from; `molecule` = the group of the library molecule New Job was seeded
 * with (ADR-030 "Clarifications at U3", item 6). */
export type SuggestionReason = "source" | "molecule" | "recent" | "sidebar";

/** What the suggestion-#1 group belongs to: a source job, or a seeding library molecule. */
export type SourceKind = "job" | "molecule";

export interface DestinationSuggestion {
  groupId: string;
  reason: SuggestionReason;
}

/**
 * The empty-query view (ADR-030 §2.3): the source's group — a source job's (`source`), or a seeding
 * molecule's (`molecule`, by `sourceKind`) — then up to 5 live recents (newest first; only those
 * beneath the active project when it is non-null), then the group open in the sidebar. A group that
 * appears twice keeps its first reason; a missing id is dropped. The source is de-duplicated out of
 * the recents first, so it never uses up one of the 5 recent slots.
 */
export function suggestDestinations(input: {
  sourceGroupId?: string | null;
  /** What `sourceGroupId` is the group of; default `"job"`. */
  sourceKind?: SourceKind;
  recent: string[];
  sidebarGroupId?: string | null;
  groups: Group[];
  activeProjectRootId: string | null;
}): DestinationSuggestion[] {
  const { groups } = input;
  const live = new Set(groups.map((g) => g.id));
  const candidates: DestinationSuggestion[] = [];
  if (input.sourceGroupId != null) {
    candidates.push({
      groupId: input.sourceGroupId,
      reason: input.sourceKind === "molecule" ? "molecule" : "source",
    });
  }
  // The source is removed from the recents BEFORE the cap, so it never eats one of the 5 slots.
  const recents = recentInProject(input.recent, groups, input.activeProjectRootId).filter(
    (id) => id !== input.sourceGroupId,
  );
  for (const groupId of recents.slice(0, SUGGESTED_RECENT_MAX)) {
    candidates.push({ groupId, reason: "recent" });
  }
  if (input.sidebarGroupId != null) {
    candidates.push({ groupId: input.sidebarGroupId, reason: "sidebar" });
  }

  const seen = new Set<string>();
  return candidates.filter((c) => {
    if (!live.has(c.groupId) || seen.has(c.groupId)) return false;
    seen.add(c.groupId);
    return true;
  });
}

/**
 * Whether a create that just succeeded (group assignment included) records its destination as
 * last-used (ADR-030 §2 "Last-used"). Only a destination that was the user's choice is remembered:
 * an explicit "Без групи" (`groupId` null) never; a derived spawn only when its picker was touched
 * (an untouched by-rule default — the source's group — is not a choice); a New Job create always,
 * except an untouched iteration (the iterated job's group) or an untouched NEB (Rust's stamp).
 */
export function shouldRecordRecent(input: {
  site: "new-job" | "derived";
  context?: DestinationContext;
  touched: boolean;
  groupId: string | null;
}): boolean {
  if (input.groupId === null) return false;
  if (input.site === "derived") return input.touched;
  if (input.context === "iteration" || input.context === "neb") return input.touched;
  return true;
}

/**
 * Whether a create should call `move_job`, and with what group id, given the picker state
 * (`groupTouched` + the value it holds — the displayed default when untouched). The rule:
 *
 * - **untouched + no group** (`pickedGroupId == null`) → **NO-OP**: nothing to file, and it does not
 *   clobber a create-path default (a derived child's source group, stamped in Rust);
 * - **untouched + a group** → assign it (the picker's default, ADR-030 §2 table);
 * - **an explicit pick** → the picker WINS, including "No group" (`null`), overriding any default;
 * - **untouched on a NEB create** (`opts.neb`) → **NO-OP whatever the picker displays** (ADR-030 §2):
 *   Rust stamped the reactant's group, and the picker may show a different default (or none, if the
 *   reactant's group had not loaded when Create was pressed). A touched NEB pick still wins.
 *
 * Pure so this branch is a testable bite rather than an inline guard buried in an async handler.
 */
export function resolveGroupAssignment(
  groupTouched: boolean,
  pickedGroupId: string | null,
  opts?: { neb?: boolean },
): { assign: false } | { assign: true; groupId: string | null } {
  if (!groupTouched && opts?.neb === true) return { assign: false };
  if (!groupTouched && pickedGroupId == null) return { assign: false };
  return { assign: true, groupId: pickedGroupId };
}
