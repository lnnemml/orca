# Module: molecules (the molecule library and the reagent catalog)

**Status:** library + reagent catalog built (Phase 2.3, Phase 4.2 tail-2); filed in the group tree
(schema v26, ADR-030 §5, unit U3 — `wiki/log.md`, 2026-12-10, "ADR-030 U3 Part A" / "Part B").
**Files:** `src-tauri/src/models/molecule.rs`, `src-tauri/src/commands/molecules.rs`,
`move_molecules` / `group_direct_counts` in `src-tauri/src/commands/groups.rs`, the v3 / v12 / v26 arms in
`src-tauri/src/db.rs`; `src/screens/MoleculesScreen.tsx` (the screen and `AddMoleculeForm`),
`src/groups/direct-counts.ts`, the molecule seed in `src/screens/new-job-draft.ts` and "Save to Library" in
`src/screens/NewJobScreen.tsx`, `src/scene/reagent-catalog.ts`; MCP readers
`src-tauri/src/mcp/tools/molecules.rs` and the `molecule:<id>` resolver in `src-tauri/src/mcp/resolve.rs`.
**Decision records:** [ADR-014](../architecture/adr-014-ai-integration-boundary.md) amendment (charge is never
defaulted silently), [ADR-030](../architecture/adr-030-organization-workspace.md) §5 and "Clarifications at U3"
(molecules in the tree), [ADR-019](../architecture/adr-019-job-organization.md) Decision 3 (promotion).

## The table

One `molecules` table serves two roles, split by `is_reagent`:

| Column | Since | Meaning |
|---|---|---|
| `id` | v3 | UUID v4 |
| `name` | v3 | free text, **not unique** (the group path disambiguates, ADR-030 §5) |
| `formula` | v3 | `''` when unknown (a bare `.xyz`; every reagent) |
| `xyz` | v3 | full standard xyz: count, comment, `element x y z` rows (Å) |
| `charge`, `multiplicity` | v3 | INTEGER, defaults 0 / 1 |
| `tags` | v3 | comma-separated free text |
| `created_at` | v3 | `datetime('now')`, UTC |
| `is_reagent` | v12 | `1` = a user reagent (the catalog's "My reagents"), `0` = a library molecule |
| `group_id` | v26 | `REFERENCES groups(id) ON DELETE SET NULL`; `NULL` = no project |

`Molecule` (`models/molecule.rs`) mirrors it one-to-one; `COLUMNS` and the positional `from_row` change
together (`group_id` is index 9). TS `Molecule` in `src/types.ts` mirrors the struct.

## Molecules in the group tree (ADR-030 §5)

- **One group per molecule**, the same tree and the same semantics as jobs (`jobs.group_id`, v16): the
  project of a molecule is the root of its group's chain; `NULL` is "No project".
- **Reagents stay global and ungrouped.** `create_reagent` never sets a group, `move_molecules` refuses a
  reagent id, `group_direct_counts` does not count one, and the reagent catalog is never scoped by project.
- **Group delete promotes molecules** to the deleted group's parent, explicitly, before the row delete, in
  the same transaction as the jobs and child groups; a post-condition refuses the delete if anything still
  names the group ([groups.md](groups.md) rule 2). `ON DELETE SET NULL` is only the fallback.
- **Organization is metadata**: no molecule command touches a file (ADR-030 §0).
- **Last-used is never written by a molecule** (ADR-030 "Clarifications at U3", item 1): the
  `recent_group_destinations` setting stays a record of job destinations. The Add Molecule form (SMILES and
  file import alike) only reads it for its default; "Save to Library", "Move selected…" and the per-row
  "Move…" neither read nor write it.

## Commands

`*_conn(&Connection, …)` helpers, each behind a thin `#[tauri::command]` that locks `DbState`:

| Command | Behaviour |
|---|---|
| `create_molecule(name, formula, xyz, charge, multiplicity, tags, groupId?)` | a library molecule; `groupId` absent / `null` = no project; a group that does not exist → `NotFound`, nothing inserted |
| `list_molecules()` | library molecules (`is_reagent = 0`), newest first, with `group_id` |
| `get_molecule(id)` | one molecule (either role); `NotFound` if absent. Also `pub(crate)` for the MCP resolver |
| `update_molecule(id, name, formula, xyz, charge, multiplicity, tags)` | full update of those fields; leaves `group_id` |
| `delete_molecule(id)` | `NotFound` if absent |
| `create_reagent(name, xyz, charge)` | a reagent: `is_reagent = 1`, mandatory charge (ADR-014), multiplicity 1, ungrouped |
| `list_reagents()` | reagents, newest first |
| `move_molecules(ids, groupId?)` (`commands/groups.rs`) | 1–500 ids → one group or none, **all or nothing** in one transaction: refuses an empty or over-long list, an unknown group or id (`NotFound`), a reagent (`Invalid`); every check before the first write; post-condition rows changed = distinct ids |
| `group_direct_counts()` (`commands/groups.rs`) | `{ group_id, jobs, molecules }` per group: what is filed directly in it (library molecules only) — the delete confirmation's counts on both screens without loading the other list |

## Pure TS cores

`filterByGroup` / `filterInProject` (`src/groups/tree.ts`, `src/groups/projects.ts`) take any item with a
`group_id` (`Filed`), so the Molecules table uses the very deep, project-scoped filter the Jobs table uses
(`filterJobsByGroup` / `filterJobsInProject` are the same functions). `deleteGroupConfirmation(groups, group,
{ jobs, molecules })` names both counts; `directCountsOf(counts, groupId)` takes them from the
`group_direct_counts` answer, and a failed read or an unlisted group is `null` — "any", never a fabricated
number ([groups-ui.md](groups-ui.md)). `suggestDestinations({ sourceKind: "molecule", … })` labels a molecule
seed's group (reason `molecule`).

## MCP readers

`list_molecules` (MCP, ADR-027 W1-M) lists molecules **and** reagents by an explicit column list, with the
formula and atom count derived from the stored xyz; `molecule:<id>` is a geometry source for `create_job`
(`mcp/resolve.rs`, through `get_molecule_conn`). Neither reads `group_id` yet (MCP organization is U4).

## Tests

`src/screens/MoleculesScreen.groups.test.tsx` (the sidebar, project scoping, bulk and per-row move, the Add
Molecule / import destinations, no last-used write, the delete counts, `groups:changed`, the load token);
`MoleculesScreen.import.test.tsx` (the charge/multiplicity confirm of a file import);
`NewJobScreen.draft.test.tsx` ("Save to Library …", "a molecule seed suggests the molecule's group …");
`new-job-draft.test.ts` (the seed's `sourceGroupId` / `sourceKind`). `commands::molecules::tests`: `create_molecule_in_a_group_reads_back_its_group` (control
`ctl:from_row_order` — swap indices 8/9 in `from_row` → red),
`create_molecule_in_an_unknown_group_is_not_found_and_inserts_nothing` (control `ctl:create_unknown_group`),
the CRUD and reagent tests. `move_molecules_*`, `group_direct_counts_*` and the promotion tests are in
`commands::groups::tests` ([groups.md](groups.md)), with
`delete_group_refusal_rolls_back_every_earlier_promotion` (a step-5 refusal undoes steps 1–4; control
`ctl:refusal_rollback`); the v26 migration tests in `db::tests`
([tauri-core.md](tauri-core.md)).

## The Molecules screen (`MoleculesScreen.tsx`)

- **Two-pane.** The same `GroupSidebar` as Jobs ([groups-ui.md](groups-ui.md)) with `items="molecules"`:
  the project switcher and "＋ New project", "All molecules" (all projects only) and "No project", the active
  project's tree, and every group action (＋, rename, move, delete) **except export** (jobs-only, ADR-030
  "Clarifications at U3", item 3). Its selection is its own, lifted to `App` (`moleculeSelection`), not
  persisted; the active project is shared with Jobs.
- **Rows** = `filterInProject(molecules, selection, verifiedRoot, groups)` over `list_molecules` (library
  molecules — reagents are not listed). A guard keeps the selection inside the project
  (`selectionInProject`), as on Jobs; the two layers scope independently.
- **Loading.** `load()` reads `list_molecules`, `list_groups` and `group_direct_counts` together, with the
  token from `beginGroupLoad()` taken **before** asking and every answer passed to `revalidate` (a failed list
  → `{ ok: false }`); a generation counter drops a superseded answer. It runs once the `groups:changed`
  listener is attached and again on every `groups:changed` (Claude's `create_group`), every sidebar
  mutation and every move. A failed counts read is `null` — the delete confirmation then says "any", never
  an invented 0.
- **Moving.** Checkboxes (header = select-all-visible) and **"Move selected (N)…"** — "(N, K hidden)…" when K
  of the checked molecules are hidden by the current sidebar or project view — → a `<GroupPicker>`
  (`bulkMoveOrigin`: a uniform selection opens on its common group, "No group" when all are ungrouped; a
  **mixed** one opens as "(mixed)" with no active row, so Enter moves nothing until the user moves or types —
  ADR-030 "Clarifications at U3", item 7; "No group" allowed; the sidebar group a suggestion; scoped by the
  verified root) → one `move_molecules(ids, groupId)` → the selection clears and the list reloads. A failed move shows the error and keeps the selection. The selection is a local `Set`
  that survives sidebar changes (its count is the whole set) and drops ids that vanished on reload. Per-row
  **"Move…"** → the picker opened on the molecule's group → `move_molecules([id], groupId)`. A sub-group
  made in either picker joins the group list at once, so it shows even when the move fails.
- **Creating** (`AddMoleculeForm`, SMILES or file import): a **Group** `<GroupPicker>` holds
  `resolveDefaultDestination({ context: "molecule", recent, groups, activeProjectRootId: verifiedRoot })` —
  the last-used destination in the project → the project root → the global last-used → no group — until
  touched; `create_molecule` gets exactly the value the picker shows. Save stays disabled until both the
  group list and last-used have loaded, so nothing is filed by a default the picker had not displayed yet.
- **The detail panel** is held by id and shows the molecule as the last load read it, so its group path
  (or "No project") follows a move; it closes when the molecule is deleted.
- **Refresh** re-reads everything (molecules, groups, counts) and clears the error banner — the way back after
  a failed load, which leaves the table empty and Add Molecule's Save disabled.

## From New Job

- **"Save to Library"** files the molecule into the New Job picker's **current value** (`pickedGroupId`,
  touched or the displayed default — beside the job being built, ADR-030 §5); the banner names the path
  ("Saved to library in ‹path›" / "Saved to library — No project"). It neither records last-used nor
  releases the pick. Like Add Molecule's Save, it is disabled until the group list and last-used have loaded
  (before that the picker's value is not the default yet); when the group list (Molecules: the screen load) failed, New Job says "Couldn't load groups." and Molecules
  "Couldn't load the library." beside the button, each with a **Retry**, and each Save handler refuses on its own while not ready
  (`modules/groups-ui.md`). From an untouched NEB draft it files the molecule
  in the reactant's group — the value the picker shows.
- **A molecule seed** ("Use") carries the molecule's group as the picker's suggestion #1, labelled "the
  molecule's group" (`sourceKind: "molecule"`; ADR-030 "Clarifications at U3", item 6); an ungrouped molecule
  gives none. The default is §2's, unchanged (last-used in the project → the root → …).
