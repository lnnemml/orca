# Module: job groups (data layer)

**Status:** data layer built (Phase 4.7.2). Schema v16 (`groups`, `jobs.group_id`) and v26
(`molecules.group_id`, ADR-030 §5) + Rust CRUD. The group **navigation UI** is Phase 4.7.3
([groups-ui.md](groups-ui.md)); group **export** is 4.7.5 ([group-export.md](group-export.md)); the molecule
side of the tree is [molecules.md](molecules.md).
**Files:** `src-tauri/src/models/group.rs`, `src-tauri/src/commands/groups.rs`, the v16 and v26 arms in
`src-tauri/src/db.rs`; the derived-child inherit lives in `src-tauri/src/commands/jobs.rs`.
**Decision record:** [ADR-019](../architecture/adr-019-job-organization.md) (Decisions 0–5),
[ADR-030](../architecture/adr-030-organization-workspace.md) (projects = roots, §1; molecules, §5).

## What a group is

A **group** is one node in the job-organization tree; the UI metaphor is a **"folder"**. Groups
are **grouping metadata over jobs, NEVER a filesystem hierarchy** (ADR-019 Decision 0). A job keeps
its isolated `job_dir` (domain rule #3) wherever it sits in the tree; **moving a job between groups
is a one-row `UPDATE jobs.group_id` with ZERO filesystem operations**. The physical directory path
never follows the logical group — so rule #3, crash-reconciliation, and killpg-by-cwd are all
preserved. `commands/groups.rs` makes **no filesystem calls at all** (production code): grep it for
`std::fs` / `job_dir` and the only hits are the `#[cfg(test)]` temp-dir cleanup and doc-comments.

## Schema (v16, v26)

```sql
CREATE TABLE groups (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    parent_id  TEXT REFERENCES groups(id),   -- adjacency list; NOT ON DELETE CASCADE
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
ALTER TABLE jobs ADD COLUMN group_id TEXT REFERENCES groups(id) ON DELETE SET NULL;       -- v16
ALTER TABLE molecules ADD COLUMN group_id TEXT REFERENCES groups(id) ON DELETE SET NULL;  -- v26
```

`molecules.group_id` has the same semantics as `jobs.group_id`: one group per molecule, `NULL` = no
project. **Reagents** (`is_reagent = 1`) stay global and ungrouped — `move_molecules` refuses them,
`create_reagent` never sets a group.

- **Adjacency list** (`parent_id`), not closure-table / materialized-path (ADR-019 Decision 2) —
  cheap rename/move/reparent (touch one row) at this scale (hundreds, not millions).
- **One group per job** — `jobs.group_id` is a single nullable FK, a **tree not tags** (Decision 1).
  `NULL` = ungrouped (the sidebar's "No project", ADR-030 §1). The `group_id` axis is **orthogonal** to the pipeline FKs
  `pathway_id` / `source_ensemble_job_id` / `reaction_reference_jobs` (Decision 5) — a job can sit in
  a group AND be a re-opt child AND be a reaction reference simultaneously.
- **`parent_id` is deliberately NOT `ON DELETE CASCADE`** — a cascade would destroy a subtree, the
  opposite of the promotion below.

FK enforcement is **ON** in this build (`SQLITE_DEFAULT_FOREIGN_KEYS=1`, measured — see the v14 note
in `db.rs`), which makes both rules below load-bearing rather than advisory.

## The two load-bearing rules

### 1. Cycle guard on `move_group`

Moving a group under its own descendant makes a node its own ancestor — any parent-walk then loops
forever and the tree is corrupt. `move_group_conn(id, new_parent_id)` **refuses** a self-parent
(`new_parent_id == id`) or a descendant-parent, detected by walking UP the new parent's chain: if
`id` is reached, the new parent is a descendant of `id`. The walk is **bounded by the group count**,
so even a pre-existing corrupt cycle can't hang the check (it returns a "hierarchy is corrupt" error
past the bound instead of spinning). `new_parent_id = None` moves to root (always allowed).

### 2. Promotion-to-parent on `delete_group`

`jobs.group_id` and `molecules.group_id` are `ON DELETE SET NULL`, so a naive `DELETE FROM groups`
would drop that group's jobs and molecules to **"No project"** — WRONG for a non-root group, and
silent. ADR-019 Decision 3 (ADR-030 §5 for molecules) mandates **promotion**: a deleted folder's
contents rise **one level**, to the deleted group's own parent. `delete_group_conn(id)`, in **one
transaction, in order**:

1. resolve `parent := groups.parent_id` of the deleted group (may be `NULL` = root);
2. `UPDATE groups SET parent_id = <parent> WHERE parent_id = ?id` — promote child **groups**;
3. `UPDATE jobs SET group_id = <parent> WHERE group_id = ?id` — promote **jobs EXPLICITLY** to the
   parent (do **not** rely on `ON DELETE SET NULL`, which would send them to root, not the parent);
4. `UPDATE molecules SET group_id = <parent> WHERE group_id = ?id` — promote **molecules** the same way;
5. **post-condition:** count the child groups, jobs and molecules still naming `id`; any → `Internal`
   error, the transaction rolls back, nothing is deleted (a missed step is loud, not a silent fall to
   "No project");
6. `DELETE FROM groups WHERE id = ?id`.

`ON DELETE SET NULL` is only the **fallback** for a group row removed outside this command. Because
child groups' `parent_id` has no cascade, the row delete **RESTRICT-fails** unless the children are
re-parented first — the same load-bearing cleanup shape as job deletion (Phase 4.7.1). Jobs and
molecules have no such net, which is why step 5 exists.

**Post-conditions (rule #9):** after a delete, (a) no job's or molecule's `group_id` points at a
non-existent group; (b) the count of (jobs + child-groups + molecules) that were under `id` is conserved
under `parent` — promoted, none lost (step 5 in the command, and the tests); (c) no `job_dir` / filesystem
is touched anywhere.

## How a job's `group_id` is set

Two write paths populate `group_id`; both are one-row `UPDATE`s, **no filesystem** (rule #3):

- **New Job (create-from-scratch).** A plainly-created job (`create_job`) is inserted **ungrouped**
  (`group_id NULL`). The frontend then files it in the New Job destination picker's group via `move_job`
  (ADR-030 §2: the picked group, or untouched its default — last-used, an iteration's job group; never
  the sidebar group). The insert itself never sets a group — pinned by `create_lists_job_as_draft`.
- **Result-derived children (the inherit default, Phase 4.7.5).** A child produced by refining or
  re-optimizing an existing job — **OptTS** (`create_optts_job`, and therefore the connectivity check,
  which routes through it), **NEB-TS** (`create_neb_job`), **DFT re-opt** (`create_reopt_job`) —
  **defaults its `group_id` to the SOURCE job's current `group_id`**, copied verbatim at create time,
  immediately after the pathway inherit. A refined child thus lands in the **same folder** as the job it
  came from — no manual re-filing. Rules: read the source's *current* group (**not** the active sidebar
  group — that is the New Job path's concern); an **ungrouped source → an ungrouped child** (inherit
  `NULL`, never a fabricated root); the inherit is **orthogonal** to the pathway attach (Decision 5) — a
  source with both a pathway and a group yields a child with both. `create_reopt_job` knows only the
  source ensemble *id*, so it reads `group_id` directly (`.optional()?.flatten()`), preserving the
  helper's contract that referential integrity stays the caller's concern (it does not newly fail on a
  missing source).

Bite-verified in `commands::jobs::tests`: `optts_child_inherits_source_group`,
`neb_child_inherits_reactant_group`, `reopt_child_inherits_ensemble_group`,
`child_of_ungrouped_source_is_ungrouped` (also asserts `COUNT(groups)==0` — kills an invent-a-root impl),
`inherit_does_not_disturb_pathway_attach`.

## CRUD surface (`commands/groups.rs`)

Internal `*_conn(&Connection, …)` helpers (unit-testable, not-found-first everywhere;
`NotFound("group {id}")` for an absent group), each with a thin `#[tauri::command]` wrapper that locks
`DbState`:

| Command | Behavior |
|---|---|
| `create_group(name, parent_id?)` | new uuid; `parent_id` (if `Some`) must exist or `NotFound` (no orphan) |
| `list_groups()` | all groups (`ORDER BY created_at, id`); the UI builds the tree from `parent_id` |
| `rename_group(id, name)` | exists-check, `UPDATE name` |
| `move_group(id, new_parent_id?)` | cycle-guarded reparent (rule 1); `None` = to root |
| `move_job(job_id, group_id?)` | job + (if `Some`) group must exist; `UPDATE jobs.group_id`; `None` = ungroup |
| `move_molecules(ids, group_id?)` | 1–500 molecule ids → one group or none, **all or nothing** in one transaction: refuses an empty or over-long list, an unknown group or id (`NotFound`), a **reagent** (`Invalid`); every check before the first write; post-condition rows changed = distinct ids |
| `delete_group(id)` | delete with promotion (rule 2) |
| `group_direct_counts()` | one `{ group_id, jobs, molecules }` per group (zeros included, `list_groups` order): what is filed **directly** in it; molecules = library only (`is_reagent = 0`). The delete confirmation's counts on both screens |

## Tests (all in `commands::groups::tests`, in-memory DB)

Happy paths (create/rename/list, move-to-root, move-job set/clear); `create_group` under a missing
parent and `move_job` to a missing group → `NotFound`; `delete_group_absent_is_not_found`. Two
**bite-verified negative controls**: `move_group_refuses_cycle` (self- and descendant-parent both
error; parents unchanged) and `raw_delete_without_reparent_hits_restrict_fk` (a bare
`DELETE FROM groups` with a child trips the RESTRICT FK — proves enforcement is ON and the promotion
re-parent is required). The headline `delete_group_promotes_children_to_parent_not_root` proves a job
lands at the **parent, not root** (the `ON DELETE SET NULL` trap), with
`delete_group_conserves_count_under_parent` for the conservation + no-dangling-FK post-condition, and
`delete_root_group_promotes_children_to_root` for the parent==root case (a molecule filed directly in a
deleted project goes to "No project"; one in its child group stays there). The conservation test counts
**jobs + child groups + molecules** (a reagent elsewhere untouched); its negative control
`ctl:promote_molecules` (drop the molecule UPDATE → the step-5 post-condition refuses the delete; drop the
post-condition too → the molecule count is red). `delete_group_refusal_rolls_back_every_earlier_promotion`
proves a step-5 refusal undoes steps 1–4 (a TEMP trigger, in-test, files a job back into the group as its
molecules leave — a simulated missed promotion; the child group, the job and the molecule stay in the group,
and the group stays); control `ctl:refusal_rollback` (`tx.commit()?` before the refusal's `return Err` → the
child group's parent is red). `move_molecules_sets_and_clears_group_id`,
`move_molecules_refuses_and_writes_nothing` (controls `ctl:move_reagent`, `ctl:move_partial` — a write per
id with the transaction committed up front moves `m1` before the bad id is refused),
`group_direct_counts_counts_jobs_and_library_molecules_directly_in_each_group`. Plus the migration tests
`migrate_v15_to_v16_adds_groups_table_and_group_id_and_preserves_jobs` and the v26 set
(`fresh_db_migrates_to_v26_with_molecule_group_id`, `migrate_v25_to_v26_keeps_every_row_and_leaves_group_id_null`,
`the_v26_arm_reruns_over_its_own_column`, `the_v26_fk_refuses_a_missing_group_and_falls_back_to_null`,
ignored `real_v25_db_copy_migrates_to_v26_without_touching_any_row`) in `db::tests`.

## Deliberately out of scope

Reactions `group_id` (ADR-019 Decision 4 — additive later with zero churn); tags / multi-membership
(one group per item); closure-table / materialized-path (Decision 2); reagents in the tree (they stay
global, ADR-030 §5).
