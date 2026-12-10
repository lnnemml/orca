# ADR-030: The organization workspace — projects, placement, molecules in the tree

**Status:** Accepted · 2026-12-07, revision 3 (forks F1–F4 decided by Anton; F5 (§3) and F7 (§7), the
orchestrator's leans, accepted with the ADR; the sticky-pick fork of round 4 decided by Anton) · DESIGN round 1: FAIL (1 HIGH, 8 MED) → revision 1 ·
round 2: FAIL (2 HIGH, 5 MED, all in New Job lineage) → escalated to Anton, who narrowed §4 to the Rust-side
writers and allowed a third round → revision 2 · round 3: FAIL (3 HIGH, all in §4) → Anton moved lineage to
[ADR-031](adr-031-geometry-lineage.md) and allowed a fourth round on the reduced text → revision 3 · round 4:
PASS WITH FINDINGS (1 MED, 3 LOW), applied at acceptance
**Amends:** [ADR-019](adr-019-job-organization.md) — Decision 0 (groups are metadata, never a filesystem
hierarchy) and Decisions 1–3 and 5 stand unchanged. This ADR gives the tree's roots a role (projects),
activates ADR-019 Decision 4 for molecules, and replaces ADR-019's "new-job creation should become
group-aware" consequence (the follow-the-sidebar default) with the placement rule below.
[ADR-026](adr-026-new-job-draft-store.md) — the group default of items 5, 9, 11 and 12 (an untouched picker
follows `activeGroupId`; a touched pick survives every reset and create) is replaced: the untouched default is
the §2 table, a deleted pick resets to it (item 9), and **a seed or a successful create resets `groupTouched`**
(§2 "Sticky picks").
**Relates:** [ADR-027](adr-027-mcp-orchestration-server.md) (the MCP surface; B7 is an amendment to it,
§7), [ADR-031](adr-031-geometry-lineage.md) (the source chain, split off at revision 3), ADR-029
(geometry by operations, wave 3 — **not yet written**),
[ADR-007](adr-007-reaction-modeling.md) / [ADR-018](adr-018-reaction-energy-reference.md) (the
scientific-relationship axes lineage must not be confused with).
**Stages:** ROADMAP M5 → "Post-M5 research fixes" → wave 2 (C1, C3, B7, molecules). C5 (the source chain)
is [ADR-031](adr-031-geometry-lineage.md). The smaller wave-2 items (A10, B12, B11, A8, B13) are **not** in
this ADR; each gets its own amendment.

## Context

The sultone study put 706 jobs and 116 groups into one database (snapshot 2026-12-07, read-only). The
group tree is four levels deep: stage › step › species › link (`a GOAT xTB`, `b SP r2SCAN-3c
(переранжування)`, `c Opt+Freq ωB97X-3c`, …). Depth counts: 4 roots, 19 / 32 / 61 groups at depths 2–4.
Leaf names repeat by design: `b SP r2SCAN-3c (переранжування)` 16 times, `c Opt+Freq ωB97X-3c` 15 times,
`a GOAT xTB` 6 times. The four roots already carry the project in their name
(`Сультони · Етап 1 · …`, `Сультони · Етап 2 · …`, `Сультони · Етап 4 · …`, `ISRIB`).

Anton's pain list (research wiki `tooling/orcastudio-ux-job-organization.md`, 2026-12-02) and his order of
2026-12-07 ("the list where a new job goes only grows… even within one project organization is already
hard; the same with molecules; work it through very thoroughly"):

1. **The group pickers are flat `<select>`s of names** — New Job and the five derived-spawn sites
   (`GroupSelect.tsx`), Jobs "Move…" (`JobsScreen.tsx:572`), and the sidebar's group "Move to"
   (`GroupSidebar.tsx:254-269`). Sixteen identical `b SP …` rows cannot be told apart; the path is nowhere.
2. **Jobs land in the wrong group** — three times in one morning. All three went to the **parent**
   (`03`, `05`) instead of its child `a`. Cause: the New Job picker defaults to the group open in the
   sidebar (`NewJobScreen.tsx:254-256`), the sidebar filter is deep, so opening the species folder to find
   the source job makes the species folder the target, and nothing says it has sub-groups.
3. **No projects**: several studies in parallel will make the tree unusable.
4. **The source chain is invisible in the app.** UI-derived children carry it only in a title prefix
   (`OptTS — <title>`); MCP jobs' input carries only the **charge** source as a comment
   (`mcp/assemble.rs:268`), while the exact geometry `source` an MCP job was created from is stored only in
   its `mcp_audit` row (`mcp/create_job.rs:271`, keyed by `job_id`, bounded at 1024 bytes, never clipped).
   Only DFT re-opt has a real FK (`source_ensemble_job_id`, v15). No molecule↔job link exists (`molecules`
   table, `db.rs:265-274`, `is_reagent` `:385`).
5. **Molecules** (32, all mode-displacement endpoints `…_plusA` / `…_minusA`, 0 reagents) are one flat
   list with free-text tags, unscoped and unsourced.

The code facts this rests on (explorer map and verifier DESIGN r0, 2026-12-07): writers of `jobs.group_id`
are `move_job_conn` (`commands/groups.rs:167`), the promotion in `delete_group_conn` (`:210`), the
source-group inherit in `create_reopt_job_conn` / `create_optts_job_conn` / `create_neb_job_conn`
(`commands/jobs.rs:107/149/196`) and MCP `create_job`'s explicit `group_id` (`mcp/steps.rs:387-389`). The
settings table is a generic key/value store (`set_setting` refuses only the MCP switch key). MCP
`create_group` already accepts an absent `parent_id`, i.e. the agent can create roots today
(`mcp/create_group.rs:44`).

Two drifts found on the way, fixed by §3: a NEB created from New Job is moved to the sidebar group even
though Rust stamped the reactant's group (`NewJobScreen.tsx:1454` vs `jobs.rs:196`); "New iteration"
ignores the source job's group and follows the sidebar.

## Decision

### 0. Invariants carried over (restated, because units will rely on them)

- **Groups and projects are metadata in SQLite. No organization operation touches a `job_dir`, a remote
  dir, or any file** (ADR-019 Decision 0, domain rule #3). Every unit states this as a post-condition:
  its commands contain no filesystem call.
- **Nothing organizational deletes a job or a molecule.** Delete-group promotion (ADR-019 Decision 3)
  applies to molecules in a deleted group exactly as to jobs (§5).
- **Organization is orthogonal to science** (ADR-019 Decision 5): group, project, lineage, pathway,
  reaction reference and re-opt ensemble are separate axes; none is derived from another.

### 1. Projects are the roots of the group tree (F1 — Anton: "root of the tree")

> **A project is a root group** (`groups.parent_id IS NULL`). There is no `projects` table and no
> `project_id` column anywhere. The project of a job, a group or a molecule is the root of its group's
> parent chain; a job or molecule with `group_id NULL` has **no project** ("Без проєкту").

Why: the tree already is the hierarchy; a second column that must agree with the root would be a second
source of truth (the ADR-007 C1 precedent: `jobs.pathway_id` only, the reaction derived through the
pathway). The cost — project-level settings (default solvent, default server) cannot hang off a row of
their own — is accepted; if ever needed, they are an additive table keyed by the root group's id.

Consequences:

- **No data migration.** Anton re-files once by hand: create the root `Сультони` and move the three
  `Сультони · Етап N` roots under it (`move_group`, metadata only). `ISRIB` is already a root.
- **The active project** is one app-level state, persisted in `settings` under `active_project`
  (`<root group id>`, or the empty string for "all projects"). It scopes the Jobs sidebar, the picker's
  search, and the Molecules screen. On every load of the group list, an id that no longer names a root
  (deleted, or moved under another group so it became a folder) falls back to "all projects" with a
  notice — never to a fabricated project and never silently to another root.
- **The sidebar** shows the active project's tree under a project switcher. Its fixed entries become "All
  jobs in this project" (the project's deep filter, as today's group filter on the root) and "Без
  проєкту" (jobs with `group_id NULL`, shown whatever project is active). With "all projects" active, the
  sidebar is today's tree. "New project" creates a root group; "New group" creates under the selected
  group or, if none, under the project root.
- **A job may sit directly in a project root** (`group_id = <root id>`): "in the project, not filed".
- **Moving a group to the root makes it a project**; moving a project under a group makes it a folder.
  Both are the existing cycle-guarded `move_group`; the move picker names the root choice "(new project)".
- **Deleting a project root** follows ADR-019 Decision 3 unchanged: its child groups are promoted to root,
  so **one project becomes N projects**, and the jobs and molecules filed directly in the root go to "Без
  проєкту". The delete confirmation says so and lists the N groups that will become projects.

### 2. The destination picker (C3; F2 — Anton: "last used")

The flat `<select>`s are replaced by **one** searchable picker at **eight** sites: New Job; the five
derived-spawn sites (DFT re-opt in Job detail, Connectivity, Scan profile, NEB band, 2D surface); Jobs
"Move…"; and the sidebar's group "Move to" (there with `moveTargetsFor` exclusions and "(new project)").
Its rules:

1. **Shown as a path, always.** The closed picker shows the chosen group's full path
   (`Сультони › Етап 4 › Крок 2 › 03 TS C–C·K⁺(DMF)ₙ` + the leaf), never the leaf alone. The same path
   appears in the Create button's confirmation line. A duplicate leaf name is always disambiguated by its
   parents.
2. **Search over the path, ordered tokens.** The query is split on whitespace into tokens. A group matches
   when there is an assignment of tokens to path segments such that each token is a case-insensitive
   substring of its segment and the segment indices are **non-decreasing** in token order (two tokens may
   fall in the same segment, in any position and possibly overlapping — each is checked independently).
   Query and segments are compared after Unicode **NFKC** normalisation, then lower-casing: `k+` finds
   `K⁺`, `dmf)n` finds `(DMF)ₙ`, and a decomposed (NFD) and a precomposed (NFC) `й` match. The displayed
   names are not changed.
   Greedy left-to-right assignment decides it. `2 03 sol` finds `…/Крок 2…/03 TS C–C·K⁺(DMF)ₙ/a SOLVATOR…`;
   `sol 03` does not. Results are scoped to the active project (a "search all projects" toggle widens),
   list childless groups before groups with children, and show each result's path and its number of
   sub-groups (job counts are not shown: the spawn panels do not hold the job list). The sidebar's group
   "Move to" lists in tree order instead ("Clarifications at U2", item 7).
3. **Suggestions** (the empty-query view): the **source job's group** when the site knows a source job (a
   derived spawn's source; New iteration's iterated job; a **conformer** seed's GOAT job — the re-opt child
   for the DFT carry; a **molecule** seed gives none: molecules have no group until U3 — replaced by
   "Clarifications at U3", item 6: the molecule's group), the
   **last-used destinations** in this project (newest first, up to 5), and the **group open in the
   sidebar** — each labelled with why it is suggested.
4. **"Has sub-groups" is a visible warning, not a block.** When the chosen group has child groups, the
   picker says so under the field ("this group has N sub-groups — the job will sit beside them, not in
   them"). This is the check that would have caught all three misfilings.
5. **Create a sub-group from the picker** ("New sub-group in «…»…") — `create_group` under the current
   choice, which then becomes the choice. No trip to the sidebar.
6. **Keyboard**: typing filters, ↑/↓ moves, Enter picks, Esc closes. Must work in WebKitGTK (live gate).

**The default** — what the picker holds before the user touches it:

| Where | Default | Was |
|---|---|---|
| New Job — blank, molecule seed, conformer seed | **the last-used destination in the active project**; none in it → the project root; no active project → the global last-used; nothing at all → no group | the sidebar group |
| New Job — **New iteration** seed (F5) | **the iterated job's group** (an iteration is usually a re-run of the same step) | the sidebar group — drift fixed |
| Derived spawn (OptTS refine ×3, Connectivity, DFT re-opt) | **the source job's group** (unchanged; Rust stamps it) | same |
| NEB created from New Job | **the reactant's group, stamped by Rust**; an untouched picker is a **no-op** for a NEB create (it does not `move_job`, whatever the picker displays) | overridden by the sidebar group — drift fixed |
| "Find conformers" (GOAT from New Job) | the New Job picker itself (same instance, same rules; it is not a separate site) | the sidebar group |
| Jobs "Move…", sidebar "Move to" | the item's current location | flat `<select>` |

**Before projects are switchable (U1 alone):** "the active project" does not exist yet, so the New Job
default is the **global** last-used, else no group, and search covers every group; U2 adds the scoping.

`resolveGroupAssignment` keeps its rule (untouched + a seed → assign the seed; explicit pick wins,
including "Без групи"; "seed" there means the displayed default, not a New Job seed), with one added case: **untouched on a NEB create → no-op**, so the Rust stamp
stands even if the reactant's group had not loaded into the picker when Create was pressed. ADR-026's
`revalidateGroup` resets a deleted pick to **this default** (not to the sidebar group) with the same notice;
its inputs therefore gain the last-used list and the iterated job's group. **Every default tier is checked
against the loaded group list** and falls through to the next tier when its group no longer exists (the
iterated job's group may have been deleted after the seed, like a last-used entry).

**Sticky picks (Anton, round 4).** ADR-026 item 5 kept a touched pick across every reset and create, so the
§2 defaults (the New iteration rule above all) would never apply after the first touched create of a session.
Now **a seed (molecule, iteration, conformer) and a successful create reset `groupTouched`**, and the picker
shows the §2 default again. In a series of creates this looks the same as before — the pick just made is now
last-used and is the default — while a New iteration lands beside its job. The project switch (U2) needs no
rule of its own: the default is recomputed from the new project.

**Last-used** is recorded after a create **and its group assignment** succeeded, when the destination was
the user's choice: every New Job create whose picker was touched or held its default (whatever that
default's origin — last-used or the project root), including "Find conformers", except a NEB with an
untouched picker; and a derived
spawn or New iteration **only when its picker was touched** (an untouched by-rule default — the source's
group, the iterated job's group, a NEB's Rust stamp — is not a choice to remember). An explicit "Без групи"
is **not** recorded. Storage: `settings` key `recent_group_destinations`, a JSON array
of group ids, newest first, de-duplicated, capped at **50** (a global cap: a project unused for 50 creates
in others loses its history and falls back to its root — accepted and stated). Per-project last-used is
derived by filtering by root; a recorded id that no longer exists is dropped on read.

Why last-used and not the sidebar or the source's group for a new step: a researcher files jobs in series
(two TS ends, five SP re-rankings) into one leaf; the sidebar is a **viewing** state and the deep filter
makes the species folder the natural thing to have open; the source's group is right for refine children
and iterations but wrong for a new step (the TS ends belong beside the OptTS folder, not in it). The
source's group stays one keypress away as suggestion #1.

### 3. Where a derived job lands (F5 — orchestrator's lean, accepted with the ADR)

- **Refine / re-opt / connectivity children**: the source job's group (unchanged).
- **New iteration**: the iterated job's group (§2 table).
- **A molecule or conformer seed**: the New Job default (last-used). A conformer seed's source job (its GOAT
  job; the re-opt child for the DFT carry) gives suggestion #1; a molecule seed gives no source suggestion
  (molecules have no group until U3 — replaced by "Clarifications at U3", item 6: the molecule's group).
- **NEB from New Job**: the reactant's group unless the picker was touched.
- **MCP `create_job` without `group_id`**: stays ungrouped (unchanged). An agent always names its target
  group in practice; inheriting the source's group would silently file an SP into the GOAT folder. B7
  (§7) adds the stored group's path to `CreateJobResult` so the agent sees where the job landed.

### 4. Lineage — moved to [ADR-031](adr-031-geometry-lineage.md)

C5 (the source chain) left this ADR at revision 3 (Anton, 2026-12-07): three DESIGN rounds failed only on
lineage, and the rest of this ADR does not depend on it. The decisions already taken — one geometry source
per job and per molecule (F4), Rust-side writers first and New Job lineage with ADR-029, NEB records the
reactant only, a source that does not resolve or whose coordinates differ yields **a job created without a
source** (not a refused create) — and every review finding are recorded in ADR-031, which is designed on its
own. Nothing in §§1–3, 5, 7 reads or writes a source; the picker's "source job's group" suggestion (§2) uses
the job the site already holds, not a lineage record.

### 5. Molecules in the same tree (F3 — Anton: "the same tree")

```sql
ALTER TABLE molecules ADD COLUMN group_id TEXT REFERENCES groups(id) ON DELETE SET NULL;
```

(The next free schema version when this unit lands.)

- One group per molecule, same semantics as jobs. **`delete_group_conn` promotes molecules** to the
  parent exactly as it promotes jobs, before the row delete; `ON DELETE SET NULL` stays only the fallback.
  Its post-condition (ADR-019 Decision 3 (b)) counts jobs + child groups + molecules.
- The Molecules screen gets the same project-scoped tree sidebar (one component, a prop for what it
  counts), path search, and "Move…" through the §2 picker.
- **Destination**: "Save to library" from New Job defaults to the New Job picker's current destination
  (the molecule sits beside the job being built); the Add Molecule form and file import default to the
  §2 New Job default. (A mode frame exported **as a molecule** does not exist today — ed6fbb8 writes an
  `.xyz` file, `ModeAnimator.tsx:188`; if ADR-031 adds it, its destination is the source job's group.)
- Tags stay as they are. **Reagents** (`is_reagent`) stay a separate, global list, not scoped by project
  and ungrouped by default; nothing here changes the reagent path.
- Names stay non-unique; the path disambiguates, as for jobs ("used in N jobs" and a molecule's source are
  ADR-031's).

### 6. What this ADR does not do

- No drag-and-drop (WebKitGTK; explicit pickers stay the ratified choice).
- No tags / multi-membership (ADR-019 Decision 1 stands).
- No change to `job_dir` layout, export projections (ADR-021), or reactions/pathways.
- No per-fragment provenance (ADR-029).
- No list paging: `list_jobs` still returns every row with its blobs (706 rows today). Measured if it
  becomes slow; not designed here.

### 7. MCP organization writes (B7; F7 — orchestrator's lean, an ADR-027 amendment written with U4)

Organization is metadata; an agent moving a job or renaming a group writes no coordinates, charge or
multiplicity, so the ADR-027 invariants hold. The amendment will:

- add **writes** `move_jobs` (1–100 job ids → one group or none), `rename_group`, `move_group`
  (cycle-guarded), each audited in the same transaction as its write (the `create_group` pattern,
  `mcp/create_group.rs:89`) and announced by `groups:changed`;
- **keep projects Anton's**: `create_group` **requires** `parent_id` (today it is optional,
  `mcp/create_group.rs:44` — a behaviour change, stated in the amendment), and `move_group` refuses a move
  to the root; the agent cannot create, delete or dissolve a project, and has no `delete_group`;
- extend the reads: `list_groups` returns each group's `path` and accepts `project` (a root id) and
  `path_contains`; `CreateJobResult` gains the stored group's path.

The amendment goes through verifier DESIGN on its own. *(Written and accepted 2026-12-10: ADR-027's
[B7 amendment](adr-027-mcp-orchestration-server.md) — forks F1 any job origin, F2 no move across
projects in one call, F3 the §2.2 search rule in Rust, F4 one audit row per moved job, F5 the two-call
route named, F6 every picker re-reads on `groups:changed`; the agent does not rename a project.)*

## Units

Each unit: implementer Part A (pure + tested) → verifier CODE → Part B (wiring/UI) → verifier CODE →
Anton's live gate → commit. The unit with schema (U3) needs `tauri dev` stopped and the DB backed up first.
Each unit updates its module pages in the same change (`groups-ui.md`, `groups.md`, `frontend.md` §New Job
draft store, a new `molecules.md` with U3, `mcp-server.md` with U4) and appends to `wiki/log.md`.

- **U1 — the destination picker (frontend only, no schema).** Part A: pure `groupPath`,
  `searchGroupsByPath` (the §2.2 rule), `suggestDestinations`, `recentDestinations` (read / record /
  drop-missing, cap 50, project filter by root), `hasSubgroups`, the default resolution of the §2 table, the
  NEB no-op case in `resolveGroupAssignment`; tests with negative controls (an unordered-token match, a
  leaf-only render, a dropped warning, a NEB create that moves each go red). Part B: `<GroupPicker>` at the
  eight sites; New Job default → last-used, New iteration → its job's group; `revalidateGroup` reset to the
  default; record after a successful create and assignment. Projects are not switchable yet: the picker
  already treats roots as projects (the path's first segment), so U2 only adds scoping.
- **U2 — projects.** `active_project` with stale-id fallback, project switcher, scoped sidebar, "Без
  проєкту", "New project", "(new project)" in the move picker, the delete-a-project confirmation; the
  picker and Molecules read the active project.
- **U3 — molecules in the tree.** `molecules.group_id`, promotion on group delete (post-condition counts
  molecules), the Molecules sidebar and Move…, destinations.
- **U4 — MCP B7** (ADR-027 amendment first, verifier DESIGN, then units).

Order: U1 → U2 → U3 → U4. U1 is independent of every other unit and removes the misfiling cause on its own.
ADR-031's units (lineage) are scheduled when that ADR is accepted.

## Consequences

- The misfiling cause (leaf-only picker + sidebar default + no sub-group warning) is removed in U1 without
  schema work.
- A project is one click to switch and costs no schema; its limits (no per-project settings row; deleting
  a project splits it) are named.
- Two more settings keys (`active_project`, `recent_group_destinations`); both tolerate stale ids.
- MCP `create_group` without `parent_id` stops working (U4).
- The source chain (C5) is not delivered by this ADR; it is [ADR-031](adr-031-geometry-lineage.md).

## Rejected alternatives

- **A `projects` table + `project_id` columns** (F1 option b): a second source of truth that must equal the
  root; a migration of every row; buys only project-level settings, which can be added later keyed by the
  root id.
- **Keep the sidebar group as the default** (F2): it is the measured cause of the three misfilings.
- **No default / forced choice** (F2): safe, but a click on every one of ~600 creates.
- **The source's group as the New Job default** (F2): right for refine children and iterations (kept
  there), wrong for a new step.
- **Molecules per project only** (F3 option b) / **leave molecules until ADR-029** (F3 option c): the
  endpoints belong beside the TS they came from; the tree costs one FK.
- (The lineage alternatives — a `job_sources` table, New Job lineage in v1, per-fragment refs — moved with
  §4 to ADR-031.)

## Revision 1 (2026-12-07) — DESIGN round 1 findings applied

1 (HIGH) "edited" defined against `seedLogIndex` and a closed list of geometry-changing ops; the
post-condition reworded; multi-fragment = the seed plus "edited", per-fragment provenance to ADR-029.
2 resolver per kind and refuse-on-unresolved named; `mode:` checks the base geometry; `file:` dropped.
3 NEB ref = reactant, product lineage an open question. 4 the MCP `mcp_audit` source corrected in Context
and backfilled. 5 NEB untouched = no-op. 6 agent cannot create projects (`create_group` requires
`parent_id`). 7 deleting a project root stated. 8 New iteration → its job's group. 9 ADR-026 amended.
10–13 anchors (`delete_group_conn`, the sidebar "Move to", `CreateJobResult`, `db.rs:265-274`), grammar
(`job:<id>/input`, invariant, ordered-token rule), last-used (no "Без групи", cap 50 stated), migration
numbering, module pages, reagents global, "Save to library" destination.

## Revision 2 (2026-12-07) — DESIGN round 2, escalation, Anton's narrowing

Round 2 (FAIL) found the New Job "edited" rule unsound against the real draft store: a trajectory-frame
seed and every non-seed `seedScene` replace the log under the recorded index (N1, N2 HIGH), undo below the
seed (N3), "Use this conformer" carries no ref (N4), and refusing an unresolvable seed would block work
(N6). Two FAILs in a row → escalated; **Anton (2026-12-07) chose to narrow §4** to the writers that hold the
source in Rust (derived children, MCP, the mode export) and defer New Job lineage to ADR-029, and allowed a
third round; he also chose **reactant-only** for NEB. Applied: §4 rewritten (no `source_edited` column, no
`job:<id>/input`, writers and per-kind comparison named, `resolve_db_conn` on the held connection, an empty
resolved atom list refuses, the assembled geometry is compared, not the input text); the MCP backfill names
its audit row and guards dangling FKs (N5); "Find conformers" placed in §2 (N7); SOLVATOR wording made
consistent (N8); last-used recorded only after the assignment and not for by-rule defaults (N9); U1's
pre-project default, source suggestion and `revalidateGroup` inputs stated; job counts dropped from search
results. The round-2 New Job findings are kept as ADR-029's starting requirements (end of §4).

## Revision 3 (2026-12-07) — DESIGN round 3, escalation, lineage split off

Round 3 (FAIL, 3 HIGH, all in §4): a 2D-surface node does not resolve through the scan resolver, so every 2D
refine would be refused; a NEB from New Job with an edited buffer passes an atom-count check with a false
ref; the derived commands receive only `input_content`, and an atom-count check cannot catch a frame
off-by-one (k±1). Plus: the mode-frame export to a molecule does not exist, the `mode:` ref is
underspecified, and extending the grammar would reach MCP. Three FAILs on one section → escalated; **Anton
(2026-12-07) moved §4 to ADR-031** and decided that a source that does not resolve or does not match yields a
job created **without a source**. Applied here: §4 replaced by a pointer; the title, stages, units (lineage
unit removed; U1 picker, U2 projects, U3 molecules, U4 MCP), consequences and rejected alternatives follow;
§5 no longer cites the non-existent mode export or "used in N jobs"; §2 "seed" in `resolveGroupAssignment`
named as the displayed default; a New Job create whose default was the project root is recorded as last-used
like any New Job default. The §4 text of revision 2 and all three rounds' lineage findings are kept in
ADR-031.

## Acceptance (2026-12-07)

Anton accepted revision 3 with F5 and F7 as written. Round 4's findings, applied: the sticky-pick fork
(MED) decided — a seed or a successful create resets `groupTouched` (§2 "Sticky picks"; ADR-026 items 5, 9,
11, 12 amended); every default tier is checked against the loaded list (LOW); the status names F5 and F7
only — there was no F6 (LOW); "Find conformers" records last-used like a New Job create (LOW). Pointers to
this ADR were added in ADR-019, ADR-026, ADR-027 (B7), `modules/groups-ui.md`, `modules/frontend.md`,
ROADMAP and `wiki/index.md`.

## Clarifications at U1 (Anton, 2026-12-07)

Two decisions taken while U1 Part B was built (log: 2026-12-07, "ADR-030 U1 Part B"):

1. **NFKC search.** `matchesPathQuery` compares the query and every segment after `normalize("NFKC")` and
   `toLowerCase()`, so `k+` finds `K⁺`, `dmf)n` finds `(DMF)ₙ`, and NFD/NFC `й` match. Only the comparison
   is normalised; the picker shows the names as stored. §2.2 now says so.
2. **The source suggestion of a seed.** A **conformer** seed offers its GOAT job's group as suggestion #1
   (for the DFT carry, the re-opt child whose row the button is on); a **molecule** seed offers none,
   because a molecule has no group until U3. §2.3 and §3 contradicted each other here and now both say
   this. The `conformer-scene` seed carries the id as an optional `sourceGroupId`.
3. **The NEB default does not fall through** (orchestrator review, 2026-12-07). For a NEB from New Job the
   untouched picker shows exactly what `create_neb_job` will stamp: the reactant's group when it is in the
   loaded list, otherwise "No group" — never the last-used or project tiers, because Rust copies the
   reactant's current `group_id`, which is already NULL for an ungrouped reactant or a deleted group. This
   narrows "every default tier … falls through" in §2 for the NEB row only.
4. **Only a create that clears the draft releases the pick** (Anton, 2026-12-07). A successful Create /
   Create & Run releases the pick (after its group assignment); "Find conformers" does not — the draft is
   not cleared, so the user's pick stays. A seed still releases it. This narrows "a successful create"
   in §2 "Sticky picks".

## Clarifications at U2 (Anton, 2026-12-10)

Decisions taken as U2 (projects) was decomposed (log: 2026-12-10, "ADR-030 U2 Part A"). They narrow or replace the
named §1 and §2 passages; the rest of §1 and §2 stands.

1. **The active project's root is the sidebar's top node.** With a project active, the tree is that project's
   subtree with the root as its single top node; clicking it is the project's deep filter. There is **no
   separate fixed "All jobs in this project" entry** — the root row is it, and carries the existing row actions
   (rename, export, move, delete) for the project. With "all projects" the sidebar is today's tree with the
   fixed "All jobs". This replaces §1's "fixed entries become 'All jobs in this project' and …".
2. **The switcher is a native `<select>` above the Jobs sidebar**: "All projects" (a real choice, and the
   state when `active_project` is absent or `""`, so a first launch changes nothing), then the roots ordered by
   `compareGroups`; beside it "＋ New project". A new project becomes active. Switching resets the sidebar
   selection to the new project's root ("All jobs" for all projects).
3. **Molecules are deferred to U3.** Molecules have no `group_id` until U3, so there is nothing to scope; the
   Molecules screen reads the active project together with its own tree in U3. This narrows U2's "the picker
   and Molecules read the active project" to the picker.
4. **"No project"** (English, like the rest of the UI) replaces "Ungrouped" and §1's "Без проєкту": the fixed
   entry for `group_id NULL`, shown whatever project is active.
5. **The fallback never judges an unloaded or failed group list.** A group list that has not loaded, or whose
   load failed, gives the result "unverified": the stored `active_project` is kept untouched. Only a **loaded**
   list can declare the id stale — deleted (not in the list) or no longer a root (now inside another group) —
   which resolves to all projects with a notice, never to another root. A transient error must not wipe a valid
   setting (the same principle as ADR-026 item 9's `listLoaded`).
6. **"Root" is one definition**: a group whose path (`groupPath`) has length 1 — the definition of
   `projectRootOf` and `buildGroupTree`, so a group with a dangling `parent_id` (an orphan) is a root and a
   project. No second `parent_id === null` check.
   §1's `parent_id IS NULL` means a parent chain of length 1 (equivalent while foreign keys are on).
7. **The sidebar's group "Move to" lists in tree order.** Moving a group targets a parent by nature, so its
   picker lists groups in tree order (`order: "tree"`: by path alone, a parent immediately before its
   descendants) instead of §2.2's childless-first order, which buries a parent after every leaf. §2.2's
   childless-first order stays for every job-filing site (New Job, the Jobs "Move…", the five spawn panels),
   where a job is meant to sit in a leaf. (Found at the U2 live use: `Sultones` sorted after ~100 leaves, in
   the empty-query list and for the query `sult`.)

## Clarifications at U3 (Anton, 2026-12-10)

Decisions taken as U3 (molecules in the tree) was decomposed (log: 2026-12-10, "ADR-030 U3 Part A"; item 6:
"ADR-030 U3 Part B"; item 7: "ADR-030 U3 — verifier findings"). They narrow the named §2, §3 and §5 passages;
the rest stands.

1. **Molecule creates do not write last-used.** `recent_group_destinations` stays a record of **job**
   destinations (§2 "Last-used"); the Add Molecule form and file import only **read** it for their default.
   "Save to Library" from New Job files the molecule into the New Job picker's current destination and
   neither records last-used nor releases the pick — the draft is not cleared, as for "Find conformers"
   ("Clarifications at U1", item 4).
2. **The Molecules screen uses the same `GroupSidebar`** with every group action (the project switcher,
   "New project", "＋", rename, move, delete), its own selection (not the Jobs one) and the shared active
   project. The delete confirmation names both the jobs and the molecules it affects, on both screens.
   Group **export** stays on the Jobs screen only.
3. **Export is unchanged.** Group and project export (ADR-021) stay jobs-only (§6).
4. **Bulk move.** The Molecules table gets checkboxes with "Move selected…" — one command for a list of ids
   (`move_molecules`) — and a per-row "Move…", both through the §2 picker.
5. **Reagents stay ungrouped.** `move_molecules` refuses a reagent id (the whole call, nothing written);
   `create_reagent` never sets a group; the direct counts do not count reagents (§5: reagents are a
   separate, global list).
6. **A molecule seed suggests the molecule's group** (Anton, at U3 Part B). New Job seeded from a library
   molecule filed in a group offers that group as **suggestion #1**, labelled "the molecule's group" — as a
   conformer seed offers its GOAT job's group (labelled "source job's group"; the molecule's is not relabelled
   as a job's). The **default is unchanged**: §2's table (the last-used destination in the active project →
   the project root → the global last-used → no group). This **replaces** §2.3's and §3's "a molecule seed
   gives none" (written when molecules had no group); an ungrouped molecule still gives none.
7. **A mixed bulk move preselects nothing** (Anton, 2026-12-10, at the U3 verifier review, option i). When the
   checked molecules sit in different groups, "Move selected…" opens its picker with the closed label
   "(mixed)" and **no active row**: Enter does nothing until the user moves (↑/↓, the mouse) or types. A
   uniform selection still opens on its common group (incl. "No group" when all are ungrouped). Reason: a
   mixed selection has no current value, and highlighting "No group" made a reflex Enter move everything to
   No project, erasing their groups. The button also counts the checked molecules the current sidebar or
   project view hides: "Move selected (N, K hidden)…" when K > 0 (the move takes the whole selection).
