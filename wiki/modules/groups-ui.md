# Module: groups UI (the Jobs and Molecules sidebars, the destination picker)

**Status:** built (Phase 4.7.3–4.7.4; the destination picker is ADR-030 U1; projects are ADR-030 U2;
molecules in the tree are ADR-030 U3). The tree sidebar + deep filter, used by **two screens** — Jobs (with a
search/status filter) and Molecules ([molecules.md](molecules.md)) — **projects** (a root group is a
project; one active project, shared by both screens, scopes the sidebar, the tables and the pickers —
[ADR-030](../architecture/adr-030-organization-workspace.md) §1), and **one searchable path picker,
`<GroupPicker>`, wherever a job, a molecule or a group is filed**: New Job, the five derived-spawn sites, Jobs
"Move…", the sidebar's group "Move to" (ADR-030 §2), and on the Molecules screen "Move selected…", the per-row
"Move…" and the Add Molecule form (§5).
**Files:** `src/groups/tree.ts` (pure group logic), `src/groups/tree.test.ts`,
`src/groups/search.ts` (pure search/status logic), `src/groups/search.test.ts`,
`src/groups/destination.ts` (+`.test.ts`, the destination-picker cores),
`src/groups/projects.ts` (+`.test.ts`, the project cores — ADR-030 U2),
`src/groups/active-project.ts` (+`.test.ts`, the active-project store), `src/groups/spawn-sites.project.test.tsx`
(the five spawn sites pass the verified root to their picker),
`src/groups/GroupPicker.tsx` (+`.test.tsx`, the picker), `src/groups/recent-destinations.ts` (+`.test.ts`,
the last-used I/O), `src/groups/useGroupPicker.ts` (+`.test.tsx`, `.groups-changed.test.tsx`; the derived-spawn
hook, `useJobGroupId`, `createSubgroup`), `src/groups/group-list-reload.ts` (+`.test.ts`, `.hook.test.tsx`, the `groups:changed`
re-read shared by the pickers), `src/groups/GroupSidebar.tsx` (+`.test.tsx`), `src/groups/direct-counts.ts` (`readDirectCounts`),
`src/jobs/CopyId.tsx` (+`.test.tsx`),
`src/jobs/job-id.ts`, `src/screens/JobsScreen.tsx` (two-pane host; `JobsScreen.id.test.tsx`,
`JobsScreen.move.test.tsx`, `JobsScreen.project.test.tsx`, `JobsScreen.counts.test.tsx`),
`src/screens/MoleculesScreen.tsx` (the second host; `MoleculesScreen.groups.test.tsx`), `src/App.tsx` (the two
lifted selections; reads the active project once at start), `src/screens/NewJobScreen.tsx` +
`src/screens/new-job-draft.ts` (the New Job picker), the five spawn sites (`scan/ScanProfilePanel.tsx`,
`scan/ScanSurface2dPanel.tsx`, `reactions/NebBandPanel.tsx`, `spectrum/ConnectivityPanel.tsx`,
`screens/JobDetailScreen.tsx`), group, picker and filter styles in `src/styles/app.css`.
**Data layer:** [groups.md](groups.md) (schema v16 + the CRUD commands this UI composes).
**Decision record:** [ADR-019](../architecture/adr-019-job-organization.md) (Decision 3);
[ADR-030](../architecture/adr-030-organization-workspace.md) §2 (the picker, its defaults, last-used,
sticky picks) — built in U1 (`wiki/log.md`, 2026-12-07, "ADR-030 U1 Part B"); §1 projects and the "Clarifications
at U2" — built in U2 (`wiki/log.md`, 2026-12-10, "ADR-030 U2 Part A" / "Part B"); §5 and the "Clarifications at
U3" — built in U3 (`wiki/log.md`, 2026-12-10, "ADR-030 U3 Part A" / "Part B").

## The single source of truth

The active selection is **one `GroupSelection` state lifted to `App`** —
`{ kind: "all" } | { kind: "ungrouped" } | { kind: "group"; id }`. It is React-only
(**not persisted** across restarts) and lives in `App` because it must survive a tab
switch to "New Job" (the destination picker offers it there). That one selection drives **three**
things, so they can never disagree:

1. **The deep jobs filter** — `JobsScreen` renders `filterJobsInProject(jobs, selection, projectRootId,
   groups)` (`filterJobsByGroup` over the project-scoped selection, below).
2. **A destination suggestion** — `App` derives `activeGroupId = selection.kind === "group" ?
   selection.id : null` and passes it to `NewJobScreen`, whose picker lists it as "open in the
   sidebar". It is **never the default**: the sidebar is a viewing state, and defaulting to it misfiled
   jobs into parent folders (ADR-030 Context). The default is ADR-030's table (below).
3. **The Move-to exclusion** — a group's move picker excludes `descendantGroupIds(groups, id)` (the group
   and its subtree — exactly what `moveTargetsFor` removes).

Filter (1) and exclusion (3) both derive from the **same** pure `descendantGroupIds` (one subtree
walk, reused — not two hand-rolled walks).

The **Molecules screen has its own** lifted `GroupSelection` in `App` (`moleculeSelection`; ADR-030
"Clarifications at U3", item 2) — the same shape and the same rules (React-only, not persisted, never a
default), separate from the Jobs one: it filters the Molecules table (`filterInProject(molecules, …)`) and is the
"open in the sidebar" suggestion of the Molecules pickers. The two screens share only the **active project**.

The **active project** is a second, separate app-level state: the `useActiveProject` store
(`active-project.ts`, below), persisted in `settings`. The selection is kept inside it by
`selectionInProject`; the two never merge.

## Pure logic (`src/groups/tree.ts`, unit-tested — no React, no `invoke`)

- `buildGroupTree(groups)` — flat adjacency list (`parent_id`) → nested `GroupNode[]`.
  Deterministic order (name, then created_at, then id). **Orphan defense:** a group whose
  `parent_id` points at a missing group is treated as a **root** — nothing vanishes.
- `descendantGroupIds(groups, rootId)` — `rootId` + all descendants. **Cycle-safe** (a `visited`
  set; the backend prevents cycles, but the UI must never hang on bad data).
- `filterByGroup(items, sel, groups)` (any `Filed` item — a job or a molecule, `{ group_id }`;
  `filterJobsByGroup` is the same function under the Jobs name) — `"all"` → all; `"ungrouped"` →
  `group_id == null`; `"group"` → **DEEP**: `group_id ∈ descendantGroupIds(sel.id)` (the group OR any
  descendant, a ratified decision — NOT a shallow `group_id === sel.id`).
- `moveTargetsFor(groups, movingGroupId)` — all groups EXCEPT `movingGroupId` and its descendants (a
  target that would create a cycle). The sidebar's move picker passes the complement, the same
  `descendantGroupIds` set, as `<GroupPicker excludeIds>`; the root is its "(new project)" choice.

- `filterGroupTree(groups, query)` — the sidebar name filter (W1-U). `null` for an empty query ("no
  filter": the user's own collapse state stands). Otherwise `{ visible, expand }`: `visible` = every
  group whose name contains the query (case-insensitive substring) **plus all its ancestors**;
  `expand` = those ancestors (forced open so the match is reachable; the match itself is not expanded —
  its children show only if they match too). A query nothing matches gives empty sets (not `null`).
  Orphan- and cycle-safe along `parent_id`.
- `collapsibleGroupIds(groups)` — the groups that have a child: what "collapse all" collapses.

## Destination cores (`src/groups/destination.ts`)

The pure cores of the [ADR-030](../architecture/adr-030-organization-workspace.md) §2 destination picker
(tests in `destination.test.ts`), used by `<GroupPicker>`, the New Job draft and `useGroupPicker`. No React,
no `invoke`, no store, no settings I/O; the orphan / cycle defenses are `tree.ts`'s, and segments are
ordered by `tree.ts`'s `compareGroups` (exported for this).

- **Paths.** `groupPath(groups, id)` is root → … → the group (orphan parent = root, cycle-safe, unknown id
  `[]`); `formatGroupPath` joins the names with ` › ` — the full path, never the leaf alone, because a leaf
  name repeats (`b SP r2SCAN-3c (переранжування)` 16 times). `projectRootOf` = the first segment's id (the
  project, ADR-030 §1); `childCount` = direct sub-groups (the "has sub-groups" warning and the result order).
- **Search.** `matchesPathQuery(segments, query)`: whitespace tokens, each a substring of a segment,
  segment indices non-decreasing, greedy left to right (`2 03 sol` matches `…Крок 2…/03 TS C–C/a
  SOLVATOR…`; `sol 03` does not). Both sides are compared in NFKC + lower case (Anton, 2026-12-07): `k+`
  finds `K⁺`, `dmf)n` finds `(DMF)ₙ`, NFD and NFC `й` match; the shown names are unchanged. `searchGroupsByPath(groups, query, { projectRootId, order? })` keeps groups under
  that root (`null` = all). `order` is `"leaves-first"` (the default: childless groups before groups with
  children, then by path segment by segment — a job is meant to sit in a leaf) or `"tree"` (by path alone, so
  a parent comes immediately before its descendants — moving a group targets a parent); both share one path
  comparator. Each result carries `{ group, path, childCount }`.
- **Recents.** Settings key `recent_group_destinations` (`RECENT_DESTINATIONS_KEY`), a JSON array of ids,
  newest first, capped at 50. `parseRecent` never throws (bad JSON, a non-array → `[]`; non-strings
  dropped); `recordRecent` prepends and de-duplicates; `liveRecent` drops ids no longer in the groups;
  `recentInProject(list, groups, rootId | null)` filters by root (`null` = every live recent);
  `serializeRecent`.
- **Defaults.** `resolveDefaultDestination({ context, iterationGroupId, nebReactantGroupId, recent, groups,
  activeProjectRootId })`: `iteration` → the iterated job's group, then (and for blank / molecule /
  conformer) the first live recent in the active project → the active project root → the first live recent
  anywhere → `null`. **Every tier is checked against `groups`** and falls through when its group no longer
  exists (an active project root that is missing skips straight to the global recent) — **except `neb`,
  which never falls through**: it is exactly what Rust will stamp, the reactant's group if it is in `groups`,
  else `null` (Rust copies the reactant's current `group_id`, already NULL for an ungrouped reactant or a
  deleted group). `activeProjectRootId` is the **verified** active project's root (`useActiveProjectRootId`),
  `null` for all projects.
- **Suggestions.** `suggestDestinations` = the source's group — a source job's (`source`), or, with
  `sourceKind: "molecule"`, the seeding library molecule's (`molecule`; ADR-030 "Clarifications at U3", item 6)
  — then up to 5 live recents (only those under the active project when it is non-null), then the sidebar
  group; a group listed twice keeps its first reason (`source` | `molecule` | `recent` | `sidebar`), a missing
  id is dropped. The source is removed from the
  recents before the cap of 5, so it never uses up a recent slot. The project filter applies to the
  recents only: the source and sidebar groups are kept even when they sit in another project.
- **Recording.** `shouldRecordRecent({ site, context, touched, groupId })`: no group → never; a derived
  spawn → only when touched; a New Job create → always, except an untouched `iteration` or `neb` (a by-rule
  default is not a choice to remember).
- **Assignment.** `resolveGroupAssignment(groupTouched, pickedGroupId, opts?)`: untouched + no group →
  no-op (a create-path default such as Rust's source-group stamp stands); untouched + a group → assign the
  displayed default; a pick wins, "No group" (`null`) included; with `{ neb: true }` an untouched picker is
  a no-op **whatever it displays**, so Rust's reactant-group stamp stands, while a touched NEB pick still
  wins.

## Projects (`src/groups/projects.ts`)

The pure cores of [ADR-030](../architecture/adr-030-organization-workspace.md) §1 and its U2 clarifications
(tests in `projects.test.ts`). **A project is a root group**; no schema. No React, no `invoke`, no store, no
settings I/O — the store over them is `active-project.ts` (next section).

- **One definition of root.** `isProjectRoot(groups, id)` = `groupPath(groups, id).length === 1` (an orphan
  with a dangling `parent_id` is a root, as in `projectRootOf` / `buildGroupTree`; cycle-safe; an unknown id
  is not). `projectRoots(groups)` = every root by `compareGroups` — the switcher's options.
- **The stored setting.** `ACTIVE_PROJECT_KEY = "active_project"`: a root group id; absent or `""` = all
  projects. `resolveActiveProject(stored, list)` takes the list as `{ ok: true; items } | { ok: false }`
  (structurally a `ListResult<Group>`) and returns `all` (absent/`""`), `project { rootId }`,
  `stale { kind: "deleted" | "not-a-root" (+ name, where it now sits) }`, or `unverified { storedId }`.
  **An unloaded or failed list is `unverified` and never stale** — the stored id is kept, so a transient error
  cannot wipe a valid setting; only a loaded list gives a verdict, and the verdict is all projects, never
  another root. Nothing scopes by an `unverified` id: the one scoping root is the store's `verifiedRootId`
  (below). `projectNotice(stale)` is the sentence ("The active project no longer exists — showing
  all projects." / "«X» is no longer a project (it is now inside ‹path›) — showing all projects.").
- **The scoped selection.** `selectionInProject(sel, rootId, groups)`: with a project active, `all` → the
  root (the root row is the project's deep filter), a group outside the root's subtree → the root, `ungrouped`
  ("No project") and a group inside it unchanged; with all projects, a group missing from the list → `all`,
  else unchanged. A `rootId` that is not a **root** in the list (`isProjectRoot`: absent, or present but now a
  child folder) scopes nothing — the all-projects case. `filterInProject(items, sel, rootId, groups)`
  (`filterJobsInProject` is the same function) = `filterByGroup` over that selection — the existing deep
  filter, composed, not a second one, for jobs and molecules alike: root selected → the project's subtree
  only (no other project's items, no `group_id NULL`); `ungrouped` → the NULL items whatever project is
  active.
- **New group's parent.** `newGroupParent(sel, rootId)`: the selected group, else the active root, else
  `null` (a new root = a new project).
- **Delete confirmation.** `deleteGroupConfirmation(groups, group, { jobs, molecules })` → `{ title,
  message }` (ADR-030 U3: the same copy on the Jobs and the Molecules screen). A non-root: "Its sub-groups,
  jobs and molecules move up to the parent — nothing is deleted." A root is "Delete project": names it, says
  its N child groups become projects and lists them by `compareGroups` (capped at 10, then "…and K more"),
  says the jobs **and** molecules filed directly in it go to "No project" (zero counts get "No jobs or
  molecules are filed directly in it."; a `null` count — not known — says "Any molecules …", never a
  fabricated number), and that nothing is deleted. The counts come from `directCountsOf(counts, groupId)`:
  the `group_direct_counts` row for the group, or `{ jobs: null, molecules: null }` when the read failed
  (`null`) or does not list the group (created after the read) — a count is only ever one the backend gave. Copy only — the
  promotion itself is ADR-019 Decision 3, unchanged. Known imprecision: an orphan root (a dangling
  `parent_id`) would be described as sending its jobs to "No project", while Rust promotes them to the
  dangling parent id; unreachable while foreign keys are on.

`draftDefaultInput(draft, recent, activeProjectRootId)` (`new-job-draft.ts`) takes the active project's root
(`null` = all projects) and passes it to `resolveDefaultDestination`: a blank draft prefers a last-used in that
project, then the root, then the global last-used; an iteration and a NEB are unmoved.

## The active project (`src/groups/active-project.ts`)

A Zustand store, `useActiveProject`, over the cores above (tests in `active-project.test.ts`). It holds the raw
`settings` value (`stored`; `undefined` until read), the last group list that loaded **successfully** (`list`),
`active` = `resolveActiveProject(stored, list)`, the stale `notice`, and a switch revision (`rev`).

- **`load()`** — called once by `App` at start: `get_settings` → `active_project` (absent = `""`). A failed read
  is all projects with no write and no notice. A read that answers after a `setActive` (the revision moved) is
  discarded — the user's switch stands. Otherwise it is judged against the last loaded list, so a read that
  answers after a list loaded is still checked.
- **`revalidate(list, token)`** — called on **every** load of the group list: `JobsScreen.load`,
  `MoleculesScreen.load`, New Job's group load and `useGroupPicker`'s (both through `createGroupListReader`; `{ ok: false }` when the load failed). Each load takes its token from
  `beginGroupLoad()` **before** it asks (`{ rev, seq }`: the switch revision and the load's order). `ok: false`
  changes nothing. A list older (`seq`) than the remembered one changes nothing. A list whose load began before
  the last `setActive` (`rev`) is remembered and may confirm the chosen id, but never declares it stale — it may
  predate the project ("＋ New project" switches right after its create, while an earlier reload is in flight).
  Otherwise a loaded list that makes the stored id stale gives all projects, writes `""`, and sets
  `notice = projectNotice(…)` — never another root. That a caller takes its token **before** `list_groups` is
  pinned for the Molecules load, New Job's group load and `useGroupPicker` (a switch while the list is in
  flight must stay `unverified`; a token taken after the await goes red): the "… token BEFORE asking …" tests
  in `MoleculesScreen.groups.test.tsx`, `NewJobScreen.draft.test.tsx`, `useGroupPicker.test.tsx`.
- **Accepted narrow window** (U2 verifier round 2, LOW-B): a list whose load began before a switch to X, and
  which shows X already moved under another group, is **dropped, not deferred** — the stale verdict is not
  applied (it may predate X), so the notice waits for the next load begun after the switch (any reload: a
  sidebar mutation, `groups:changed`, a navigation). Nothing wrong is written meanwhile: X stays the chosen,
  unverified id and scopes nothing (`verifiedRootId` is `null`). No trivially safe fix exists — deferring the
  verdict would need the store to re-ask on its own, and a pre-switch list cannot tell "moved" from "not yet
  created".
- **`setActive(rootId | null)`** — the user's switch: applied at once, the notice cleared, `rootId ?? ""`
  written. An id the last list does not show as a root yet (a project created a moment ago, a list that failed
  to reload) is kept `unverified`, never `stale`, until the next successful load judges it.
- **Writes** go through one promise chain (in call order); a failed write is logged (`console.error`) and never
  thrown.
- **`useActiveProjectRootId()`** — the root every consumer scopes by: `verifiedRootId(active)`, i.e. the id only
  when `status === "project"`, else `null`. Never the unverified stored id: `searchGroupsByPath` drops every
  group when the root is absent from the list, so an unchecked id would empty the picker.

## The sidebar (`GroupSidebar.tsx`)

**One component, two hosts** (ADR-030 "Clarifications at U3", item 2): `JobsScreen` and `MoleculesScreen`.
Props: `groups`, `selection` + `onSelect` (the host's own lifted selection — App holds one for each screen),
`onChanged` (the host reloads its groups, its items and the counts), `onError`, `projectRootId` (the verified
root) + `onSwitchProject`, `projectNotice` + `onDismissProjectNotice`, `directCounts` (the host's
`group_direct_counts` answer, `null` = not read) and `items` — `"jobs"` (default: "All jobs", the export
action) or `"molecules"` ("All molecules", **no export action**: group and project export stay jobs-only,
ADR-030 "Clarifications at U3", item 3). Every other group action is the same on both screens.

At the top, the **project switcher**: a native `<select aria-label="Project">` — "All projects" first (the
state when `active_project` is absent or `""`), then `projectRoots(groups)` — with **"＋ New project"** beside
it (an inline name input → `create_group(name, null)` → reload → the new root becomes active). A switch calls
the host's `onSwitchProject`, which sets the (shared) active project and moves the host's selection to the
new root ("All jobs" / "All molecules" for all projects). Under the switcher, the stale-project **notice** with a ✕ to dismiss it.

Then the fixed entries: **"All jobs"** / **"All molecules"** (no filter) only when all projects are shown,
and **"No project"**
(`group_id IS NULL`) always, whatever project is active. Then the tree with per-node **expand/collapse**:
with a project active, `buildGroupTree` over the project's subtree (`descendantGroupIds(groups, root)`), so the
**root is the single top node** — clicking it is the project's deep filter and its row actions (＋, rename,
move, export on Jobs, delete) are the project's; with all projects, `buildGroupTree(groups)`. The filter box and
Collapse all work on the groups shown. Clicking a node sets the lifted `GroupSelection`. Per-group inline
actions (revealed on row hover; **no drag-and-drop** — an explicit picker is the ratified choice, DnD over
WebKitGTK deferred):

- **New subgroup** (`＋`) — an inline name input → `create_group(name, parentId)`. The bottom **"＋ New group in
  «leaf»"** creates under `newGroupParent(selection, projectRootId)` (the selected group, else the project
  root); when that is `null` (all projects, nothing selected) the button is hidden and a root is made with
  "＋ New project". Enter followed by a blur creates once.
- **Rename** (`✎`) — an inline input (Enter/blur commits, Escape cancels) → `rename_group(id, name)`.
- **Move to…** (`⇄`) — a `<GroupPicker>` opened at once on the group's current parent, with the group and
  its descendants excluded, the root choice named **"(new project)"** (a root group is a project,
  ADR-030 §1), no sub-group warning (a parent is a normal target for a group), **tree order** (`order="tree"`: a parent
  before its descendants, not after every leaf) and the active project's scope
  (so moving the project's own root under another project needs "Search all projects") → `move_group(id,
  target | null)`. Esc, a click outside or ✕ cancels. Moving the active project under a group needs no special
  case: the reload's `revalidate` finds it is no longer a root and shows the notice.
- **Delete** (`🗑`, titled "Delete project" on a root) — a `confirm` (`@tauri-apps/plugin-dialog`, warning)
  whose title and text are `deleteGroupConfirmation(groups, group, directCountsOf(directCounts, group.id))` —
  the jobs **and** molecules filed directly in it, as `group_direct_counts` last answered (both hosts read it
  with every group reload, through `readDirectCounts`; a failed read is `null` → "Any jobs and molecules …",
  never an invented 0) → `delete_group(id)`. Deleting the **active** project switches to all
  projects (`onSwitchProject(null)`: no notice — the user did it) before the reload; otherwise, if the deleted
  group was selected, the selection falls back to "All jobs" (the project's root, by the guard).

Every mutation calls `onChanged()` (the host reloads its groups, its items and the counts). The sidebar re-implements **none** of the
cycle guard beyond hiding self+descendants from the Move-to targets — the backend `move_group` is the
source of truth (it re-validates and would reject a cycle); the UI just avoids offering an invalid
target.

The sidebar has a **filter box** and a **Collapse all** button above the tree. While the filter is
non-empty the tree shows `filterGroupTree`'s `visible` groups, and a group is open iff it is in
`expand`; the user's `collapsed` set is **never written by the filter**, so clearing it (the ✕, Esc
or an empty box) restores exactly the state the user left. While filtering the twisties and Collapse
all are inert (they would change state the filter hides). Nothing visible shows "No groups match".
Collapse all sets `collapsed = collapsibleGroupIds(shown groups)`.

## Inline job rename (`jobs/InlineRename.tsx`, unit 3)

A small reusable `<InlineRename value onCommit onCancel>` edits a job's **display title** in place,
used at BOTH the Jobs-list row (below) and the job-detail header ([results-ui.md](results-ui.md)).
Display = the title + a pencil; the pencil (or a double-click on the title, for the non-clickable
header) opens an `<input>`. **Enter** commits, **Esc** cancels, **blur** (click-away) commits — with
Esc/blur **disambiguated explicitly** (a `handledRef`: Enter/Esc already resolved the edit, so the
`blur` fired by the input's unmount is a no-op — otherwise Esc would commit through the follow-on
blur). Commit is `sanitizeRenameInput(draft)` (`jobs/rename.ts`) — the **UX echo** of the Rust guard:
`String.prototype.trim()` (leading/trailing only, matching `str::trim` — no internal collapsing),
`null` when empty, so it can never disagree with what `rename_job` stores/refuses (bite-tested in
`rename.test.ts`). Commit is skipped when the result is null (empty) or unchanged; the Rust
`rename_job` stays authoritative. In the clickable row the pencil and the editing `<input>`
**`stopPropagation`** so an edit never triggers open-detail navigation. **Not retroactive:** a
derived child's baked-in `— <old title>` (e.g. a re-opt child) is a create-time snapshot and is not
rewritten.

## Two-pane Jobs view (`JobsScreen.tsx`)

`JobsScreen` owns the `groups` list (`list_groups`) and the jobs list (`list_jobs`), and lays the
sidebar beside the table. Each row's title cell is an `<InlineRename>` (→ `rename_job` then `load()`
to reload); the row keeps its existing click (open detail) + Cancel / Run / Delete,
and gains a **"Move…"** action → a `<GroupPicker>` opened at once on the job's current group (its path, the
sub-group warning, "No group", the sidebar group as a suggestion, "New sub-group in «…»…") →
`move_job(job.id, group | null)` (a job has no cycle concern, so every group is a valid target); the picker
sits in a `stopPropagation` wrapper so a pick never opens the job, and is scoped to the active project. A
sub-group created there joins `groups` at once, so it is shown even when the move that follows fails.

`load()` passes every group-list answer to `useActiveProject.revalidate` with the token it took before asking
(`{ ok: false }` when `list_groups` failed). Reloads overlap (`job:status`, `groups:changed`, Refresh, a sidebar
mutation), so `load()` carries a generation counter: only the newest load's answer (jobs, groups, error, the
loading flag) is applied — a superseded answer never overwrites newer data. A guard effect keeps the selection inside what the sidebar shows — `selectionInProject(selection,
projectRootId, groups)`, once a list has answered: with a project active, "All jobs" and a group outside it go
to the project's root; with all projects, a group that vanished (deleted elsewhere) goes to "All jobs".
`switchProject(rootId)` = `setActive(rootId)` + the selection set to the root (`{all}` for all projects). Every
`load()` also reads `group_direct_counts` (`readDirectCounts`, its own catch — a failed count never fails the
list) and passes it to the sidebar as `directCounts`. That is one extra read per reload, and Jobs reloads on
every `job:status` too — accepted: the query is one grouped `SELECT` over the groups, and a delete
confirmation must never word stale counts (verifier note, U3 LOW-5).

`groups:changed` (ADR-027 M4 amendment item 7, redefined by the B7 amendment item 9): Claude's
`create_group`, `move_jobs`, `rename_group` and `move_group` tools change groups or job membership while the
screen is open, and Rust emits the payload-free `groups:changed` once the change is committed — it means
"groups or job membership changed: re-read groups (and jobs, where shown)". The subscription
is `subscribeGroupsChanged` (`src/jobs/groups-changed.ts`), used through `subscribeJobsReload`
(`src/jobs/jobs-reload.ts`; see `modules/frontend.md` §Claude's jobs): the screen reloads its `load()`
(`list_jobs` and `list_groups`) on `groups:changed` and on `job:status`, reads its list once both
listeners are attached, and disposes them on unmount; a failed registration is shown in the error
banner, never an unhandled rejection. So a job the agent moved re-renders in its new group, the delete
confirmation's `group_direct_counts` are re-read, and a group the agent moved appears under its new parent in
the sidebar without a click. A re-read whose `list_groups` fails keeps the previous jobs and groups (the
rejection skips every `set…`; only the error banner shows), and the generation counter applies only the
latest answer. The Molecules screen does the same in its own `load()` (`MoleculesScreen.tsx`'s
`subscribeGroupsChanged`). Tests: `JobsScreen.groups-changed.test.tsx`, `JobsScreen.claude.test.tsx` "the
reloads", `MoleculesScreen.groups.test.tsx` "the group list load". The app's own group commands emit
nothing: their caller already reloads.

## Search / status filter, composed on the group filter (`search.ts`, Phase 4.7.4)

The rendered rows are **`filterJobsBySearch(filterJobsInProject(jobs, selection, projectRootId, groups),
query, statuses)`** — the project-scoped group filter runs **first**, the search/status filter **second**, so search
narrows WITHIN the selected group's subtree and never re-widens to all jobs. Both are pure functions
over `Job[]`; the composition is the single load-bearing invariant here (a regression would show jobs
outside the selected group when a search is active — a `search.test.ts` composition test pins it).

`filterJobsBySearch(jobs, query, statuses)` (`src/groups/search.ts`, unit-tested, no backend):
- **query** — case-insensitive **substring** (not FTS5, not fuzzy) over `title` OR the job's
  **method**, where method is `parseMethodLine(input_content)` = the first `!` keyword line stripped
  of its `!` (client-side, NOT a column / SQL — e.g. `"! r2SCAN-3c Opt Freq"` → `"r2SCAN-3c Opt
  Freq"`, `""` if there is no `!` line);
- **job id** — the query also matches when it is a job-id prefix (`jobIdPrefixOf`): hex digits and
  dashes only, **at least 4 hex digits** (`JOB_ID_PREFIX_MIN`; "ab" would match half the list), case-
  insensitive, a pasted full UUID works, and the trailing `…` / `...` the wiki and the log write after
  a short id is ignored. A **prefix** only — not the middle of an id. ORed with title and method;
- **status** — the job's status ∈ `statuses`, or all when `statuses` is empty;
- ANDed; **empty query + empty statuses ⇒ identity** (drops nothing).

The search box + the seven **status chips** (draft…cancelled toggles) + a Clear affordance are
**local** state on `JobsScreen` (not lifted to `App`, not persisted). The empty-state is three-way:
"No jobs yet" (`jobs` empty) vs "No jobs in this group" (or "No jobs without a project" for "No project";
`groupJobs` empty) vs **"No jobs match this filter"** (the search over-narrowed) — so an over-narrow combination reads as a filter, not an empty
app.

## Job id and duplicate titles (`src/jobs/job-id.ts`)

The Jobs list and the job-detail header show the id through these pure helpers (W1-U):
`shortJobId(id)` = the first 8 characters of the id (the form the wiki, the log and the briefs use);
the **full** id is what a copy action puts on the clipboard. `duplicateTitleRows(jobs)` returns the ids
of the rows whose title is shared by at least one other job **in the list passed in** (the visible
rows), so those rows get the created time (`withoutSeconds(formatLaptopUtc(created_at))`, local `YYYY-MM-DD HH:MM`) beside
the title. Titles are compared NFC-normalised, trimmed and whitespace-collapsed (the browser collapses
whitespace, so such titles look identical) and **case-sensitively** (`TS` and `ts` already look
different, so they are not flagged); empty titles are not flagged.

`<CopyId id>` (`src/jobs/CopyId.tsx`) is the chip: the short id in monospace (the full id as its
tooltip) and a copy button, in each Jobs row's title cell and in the job-detail `<h2>` beside the
title. Copy calls `navigator.clipboard.writeText(fullId)`; no clipboard plugin is installed. If the
API is absent or the write rejects, the **full** id appears in a read-only field, focused and
selected, with "press Ctrl+C". `navigator.clipboard.writeText` is measured to work in this app's WebKitGTK
webview (the ⧉ button turned ✓ and the full 36-character id pasted; live gate, Anton, 2026-12-06,
rule #10); the Ctrl+C field is the fallback for a webview where it does not. The chip
`stopPropagation`s, so copying never opens the job. A row whose title is in
`duplicateTitleRows(visibleJobs)` shows `withoutSeconds(formatLaptopUtc(created_at))` after the title. The
Jobs search box reads "Search title, method or job id…".

## Multi-job selection export (the third export projection, driven from Jobs view)

The Jobs table carries a **multi-select** that drives the selection export (`export_selection`, see
[group-export.md](group-export.md)). It is a `selected: Set<string>` state **local** to `JobsScreen` —
like the search/status filter it is **NOT lifted to `App` and NOT persisted** across restarts. The `Set` is
**authoritative**, which yields two ratified forks:

- **Selection persists across filter changes.** Toggling search / status / the sidebar group does not touch
  `selected` — a picked job stays picked even when the current filter hides it, and the toolbar count reflects
  the **full** `Set`, not the visible subset. This is deliberate (a cross-group selection is the whole point of
  the third projection — the picked jobs may live in different groups and be filtered out of the current view).
- **Clear selection is always available when the selection is non-empty** (it empties the `Set` and closes the
  chooser), independent of any filter.

UI pieces:

- **A leading checkbox column.** The header checkbox is **select-all-visible**: it adds/removes **exactly the
  currently visible jobs** (`visibleJobs`), leaving any selected-but-filtered-out job untouched; it renders
  checked only when every visible job is already selected. Each row's checkbox toggles that one id and
  **`stopPropagation`s** (both the cell and the input) so ticking a box never triggers the row's open-detail
  navigation — the same row-action pattern as `InlineRename` and Move…/Delete.
- **A selection toolbar beside Refresh**, shown only when `selected.size > 0`: **"Export selected (N)…"** opens
  the **same Curated/Full chooser** as `GroupSidebar.runExport` (an inline `exportChoosing` toggle → Curated…/
  Full… → `exportSelection([...selected], mode)`), reporting the created path via the native `message()` toast;
  plus an always-present **"Clear selection"**. `exportSelection` (`src/export/save.ts`) mirrors `exportGroup`
  exactly (folder-open → `invoke("export_selection", { jobIds, destParent, copyMode })`). The selection is left
  intact after a successful export.

## The destination picker (`GroupPicker.tsx`)

`<GroupPicker groups value onChange …>` is a **controlled, presentational** picker — no `invoke`, no store;
the host decides what a pick means and owns the group list. It replaces the flat `<select>`s
(ADR-030 §2):

- **Closed**: a button showing the chosen group's **full path** (ancestors muted, the leaf emphasised; the
  text is exactly `formatGroupPath`), or "No group" / `rootOptionLabel` for `null`. A value missing from
  the list shows as itself — "‹id› — group list not loaded" while the list is loading or failed
  (`listLoaded={false}`, ADR-026 item 9), "‹id› — group not found" otherwise.
- **The sub-group warning** (`warnOnSubgroups`, default on): under the field, "This group has N sub-groups —
  the job will sit beside them, not in them." (`itemNoun`, default "the job"; the Molecules pickers say "the
  molecule" / "the molecules"). Off for the sidebar's group move.
- **Open**: a panel portalled into `document.body` and positioned `fixed` from the trigger's rectangle
  (below it, above it when there is less room below; at least 380 px wide, clamped to the viewport;
  re-placed on a resize and on a scroll of any ancestor — a scroll of the panel's own list is ignored), so the
  narrow sidebar (`overflow-y: auto`) and the Jobs table cannot clip it; in a window too short for either side
  (`panelPosition`) the height is floored at a usable minimum and the panel slides over the trigger, inside the
  viewport, rather than vanish. A click outside both the field and the panel closes it. It has a search field. An
  empty query lists the explicit null choice (when `allowUngrouped`), then the **Suggested** rows from
  `suggestDestinations` (`sourceGroupId` + `sourceKind`, `recent`, `sidebarGroupId`), each labelled "source
  job's group" / "the molecule's group" / "recently used" / "open in the sidebar", then **All groups**; a query lists `searchGroupsByPath` matches,
  then the null choice. Each row shows its path and its number of sub-groups. `excludeIds` are never
  offered.
  The `order` prop (`"leaves-first"` default, or `"tree"`) is passed to both `searchGroupsByPath` calls (the
  matches and the "All groups" list); only the sidebar's group Move to sets `"tree"`.
- **Project scope**: `projectRootId` (the **verified** root, `useActiveProjectRootId`, at every site)
  scopes search, the "All groups" list and the recent suggestions. With a project it shows a **"Search all
  projects"** checkbox under the search field: checked, search and "All groups" cover every group; the
  suggestions are unchanged (recents filtered by project; the source and sidebar groups kept). Not persisted —
  unchecked on every open. A click on it keeps the focus in the search field.
- **Keyboard**: typing filters, ↑/↓ move the highlight (the current value is highlighted on open; a scope
  change re-highlights), Enter picks the highlighted row, Esc closes (`onDismiss`); a click outside closes too.
  Tab moves between the panel's own controls; **Tab off its last control (Shift+Tab off its first) closes it
  without a pick** (`onDismiss`) and moves the focus to the element after (before) the trigger — the panel is
  portalled to the end of `<body>`, so the browser's own next stop would be outside the page.
- **New sub-group in «leaf»…** (`onCreateSubgroup(parentId, name) => Promise<id>`): a name field under the
  list; the host calls `create_group` (`createSubgroup` in `useGroupPicker.ts`) and adds the group to its
  list, and the new id becomes the value and the focus returns to the trigger. A failed create is shown in the
  panel and picks nothing. The host appends the group at once and then **starts a fresh read** of the list
  (`reload()` of `useGroupListReload`), so a read asked before the create cannot answer after it and drop it
  (New Job and `useGroupPicker` do). All three appends skip a group the list already holds (a read can answer before
  the create resolves). The Molecules screen's append is not followed by a read: a display-only race that heals on
  its next `load()`.
- **`mixed`** (the Molecules "Move selected…" over molecules in different groups; ADR-030 "Clarifications at
  U3", item 7): the closed field says "(mixed)" and the empty-query list opens with **no active row** — Enter
  picks nothing until ↑/↓, the mouse or a query makes a row active (a query starts at its first match). A
  uniform selection passes its common group as `value` and keeps the usual highlight.
- `autoOpen` opens it on mount (the Move pickers); `compact` is the small size of the spawn panels and
  the Move pickers.

Tests: `GroupPicker.test.tsx` (jsdom). Its WebKitGTK behaviour — the panel's position and clipping, focus,
keyboard, scrolling — is Anton's live gate.

## Last-used destinations (`recent-destinations.ts`)

`loadRecentDestinations()` reads settings key `recent_group_destinations` through `get_settings` and
`parseRecent` (a failed read → `[]`); `rememberDestination(id)` re-reads the stored list, `recordRecent`s
the id (newest first, de-duplicated, cap 50) and writes it with `set_setting` (a failed write is logged,
never thrown — it cannot block a create), resolving to the new list. When that re-read fails nothing is
written, so a history it could not see is never overwritten with `[id]`. Which creates are recorded is
`shouldRecordRecent`'s (above); every caller records **after** the job's group assignment succeeded.

## The New Job destination (`NewJobScreen.tsx`, `new-job-draft.ts`)

The "Group" field beside the title is a `<GroupPicker>`, and a line under the row says "Will be created
in: ‹path›".

- **The untouched default** is `resolveDefaultDestination(draftDefaultInput(draft, recent, projectRootId) +
  groups)`:
  an iteration → the iterated job's group; a NEB route (`nebRouteOf`: a payload and a NEB keyword) →
  exactly what Rust will stamp: the reactant's group (`NebPayload.reactantGroupId`, display only), or "No
  group" when the reactant is ungrouped or its group is gone — never last-used; otherwise the first live
  last-used destination in the active project, else the project's root, else the first live last-used
  anywhere, else no group. An effect writes it into the draft's `pickedGroupId` while the picker is untouched,
  once both `list_groups` and the recents have loaded, and rewrites it when the project switches (a touched
  pick stays). The mount's group load calls `revalidate` first, so `revalidateGroup` resets a deleted pick to
  the default of the project as it now stands. A stale-project notice is shown under the "Will be created in"
  line, with Dismiss. Caveat: `reactantGroupId` is
  captured at Generate, so a reactant moved afterwards makes the display stale (Rust stamps its group at create).
- **Suggestions**: the draft's `sourceGroupId` (an iteration's job; a conformer seed's GOAT job or re-opt
  child — "source job's group"; a grouped molecule seed's group — `sourceKind: "molecule"`, "the molecule's
  group", ADR-030 "Clarifications at U3", item 6; an ungrouped molecule gives none), the recents, the sidebar
  group. A molecule seed's default is unchanged (§2: last-used in the project → the root → …).
- **"Save to Library"** files the molecule into the picker's **current value** (`pickedGroupId` — touched or
  the default it shows) via `create_molecule(…, groupId)`; the banner names where ("Saved to library in
  ‹path›" / "Saved to library — No project"). It is disabled until the destination is ready (the group list
  and last-used loaded). When `list_groups` failed the reason ("Couldn't load groups.") and a **Retry** stand
  beside it; the handler itself refuses while not ready, whatever the button says. It is not a job create: it neither records last-used nor releases the pick (ADR-030
  "Clarifications at U3", item 1).
- **A pick** is `pickGroup(id)` (touched). **A seed releases it** (untouched, no group until the default
  resolves), and so does **a successful create that clears the draft** (Create / Create & Run, after its
  assignment), when the pick is unchanged since the create started (`groupPickRev`). "Find conformers"
  keeps the draft and so keeps the pick; "New draft" keeps it too. A touched pick whose group was deleted goes
  back to the default with a notice (`revalidateGroup`). See `modules/frontend.md` §New Job draft store.
- **Filing** (`fileCreatedJob`, for Create, Create & Run and "Find conformers" alike): from the state
  captured at the click (`captureCreateStart`), `resolveGroupAssignment(touched, picked, { neb })` →
  `move_job` when it says assign; then `shouldRecordRecent({ site: "new-job", context, … })` →
  `rememberDestination`; then, for Create / Create & Run only, `releaseGroupPickAfterCreate`. A failed
  `move_job` records and releases nothing; its error names the job. Accepted quirk: "Find conformers"
  from an untouched NEB draft files the GOAT job into the reactant's group (the displayed default — the
  GOAT create is not a NEB) and records it as last-used.

Tests: `NewJobScreen.draft.test.tsx` "the destination: ADR-030's default, last-used recording, sticky
picks" and the create tests; `new-job-draft.test.ts` for the pure parts.

## The derived-spawn picker (`useGroupPicker`)

The same `<GroupPicker>` (compact) sits at the **five result-derived spawn sites**, defaulting to the
**source** job's group — a refined or re-opt child belongs with the job it came from, the same rule as
Rust's source-group stamp.

`useGroupPicker(seedGroupId)` is thin glue: `groups` via `useGroupListReload` (below) — read on mount and
again on every `groups:changed`, so the closed picker's path follows a group the agent renamed or moved —
`projectRootId` (the verified root, for the picker), the recents via
`loadRecentDestinations`, `pickedGroupId` + `groupTouched` with the follow-the-seed-until-touched sync (a
seed that arrives after an async `useJobGroupId` fetch still lands), `onCreateSubgroup`, and
`assignPicked(jobId)`, which the site calls after each child's create: `resolveGroupAssignment` → `move_job`,
then — only after the move succeeded and only for a **touched** pick — `rememberDestination`
(`shouldRecordRecent({ site: "derived" })`; the untouched source group is a rule, not a choice). The source
group is the picker's suggestion #1.

| Site | Source (default) | Children moved |
|---|---|---|
| `scan/ScanProfilePanel.tsx` — Refine with OptTS | `useJobGroupId(jobId)` | the OptTS child |
| `scan/ScanSurface2dPanel.tsx` — refine a 2D-surface node | `useJobGroupId(jobId)` | the OptTS child |
| `reactions/NebBandPanel.tsx` — Refine TS with OptTS | `useJobGroupId(jobId)` | the OptTS child |
| `spectrum/ConnectivityPanel.tsx` — Verify connectivity | `useJobGroupId(tsJobId)` | **both** forward + backward |
| `screens/JobDetailScreen.tsx` — Re-optimize top-k | `job.group_id` (in hand) | **all k** fan-out children |

An untouched picker over an **ungrouped** source is a no-op, so the child keeps Rust's stamp; an explicit
"No group" pick moves it out. The pick (an id) is kept across a re-read; the hook revalidates no pick (the
agent deletes no group, so a held id stays valid). Tests: `useGroupPicker.test.tsx`,
`useGroupPicker.groups-changed.test.tsx`.

## The pickers' `groups:changed` re-read (`group-list-reload.ts`)

A view that holds its own group list for a picker — `useGroupPicker` (the five spawn sites) and New Job's group
load — re-reads `list_groups` on `groups:changed` through one helper (ADR-027 B7 amendment, item 9):

- **`createGroupListReader({ read, apply, failed })`** — the pure core. Each `load()` takes the active-project
  token (`beginGroupLoad`) **before** `read()` asks, and passes every answer to `revalidate` (`{ ok: false }`
  for a failure or a non-list answer). Only the **latest** load's answer reaches `apply` (a generation
  counter); a superseded one, success or failure, changes nothing locally. A **failed** read never calls
  `apply` — the previous list stays (ADR-026 item 9, "a failed list changes nothing") — and reaches `failed`.
  After `dispose()` nothing is asked and nothing applies.
- **`useGroupListReload(read, apply, failed?, bridge = tauriBridge)`** — subscribes the reader to
  `groups:changed` (`subscribeGroupsChanged`) for the component's life: the first read waits for the listener
  to attach ("listen first, then ask"); a registration that fails is logged and the list is read anyway; the
  listener and the reader are disposed on unmount. The latest `read`/`apply`/`failed` are used; `bridge` must
  be stable. `readGroupsOnly` is the `read` of a view that needs the list only. It returns a stable
  **`reload()`**: one more read through the **same reader**, so it bumps the generation and supersedes a read
  already in flight, and it obeys the other two rules (a failure keeps the list; the token is taken first). A
  view's own create and a Retry use it; it is never a direct `setGroups`. A no-op after unmount.

New Job's `read` is `list_groups` with the last-used destinations — read with the **first** list only; a
re-read keeps the held ones (`recentRef`), so a re-read in flight across New Job's own create cannot put back
the list from before it. Its `apply` runs `revalidateGroup` on every new list; its `failed` reads the recents
only if none are held and marks the list failed. With the list still not loaded, "Save to Library" says
"Couldn't load groups." beside its disabled button and a **Retry** calls `reload()`; nothing is picked or
recomputed meanwhile (the untouched default waits for a list). The Molecules screen's Add Molecule form has the
same Retry (`destination.groupsFailed` / `onRetryGroups`, which loads the screen again); its reason reads "Couldn't
load the library." because that load is all-or-nothing (molecules, groups, counts), not only `list_groups`. An agent's change records nothing in `recent_group_destinations`. The Jobs and
Molecules screens keep the same three rules (latest wins, a failure keeps the list, the token before asking)
inside their own `load()`, which reads the rows with the groups. Tests: `group-list-reload.test.ts`,
`group-list-reload.hook.test.tsx` (`reload()` obeys the generation), `useGroupPicker.groups-changed.test.tsx`,
`useGroupPicker.test.tsx` (the create-vs-stale-read race; a failed `listen` registration leaves the mount
read), `NewJobScreen.groups-changed.test.tsx`, `NewJobScreen.draft.test.tsx` and
`MoleculesScreen.groups.test.tsx` (the handler guards, the reason and Retry).

## The one Rust touch

`Job.group_id` was surfaced on the model (`models/job.rs`: appended to `COLUMNS` at row index 14,
`from_row`, and the struct field) so `list_jobs`/`get_job` carry it. **No new command, no migration,
no schema change** — the v16 column and all group commands already exist (4.7.2). `types.ts` gained
`Job.group_id: string | null` and the `Group` interface.

## Out of scope (deliberately)

Drag-and-drop; reactions grouping; group export from the Molecules screen (jobs-only, ADR-030 "Clarifications
at U3", item 3); persisting either screen's selection or the search/status filter across restarts — only the
active project is persisted; a backend/FTS5 query (search is frontend substring over the in-memory list).
