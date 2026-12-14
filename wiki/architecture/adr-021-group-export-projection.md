# ADR-021 — Group export is a PROJECTION, never a rename of the canonical dirs

**Status:** accepted (Phase 4.7, unit 4.7.5, 2026-08-14).
**Context builds on:** [ADR-019](adr-019-job-organization.md) (groups = a tree of metadata in SQLite,
never a filesystem hierarchy; `job_dir` never follows the group), [ADR-020](adr-020-optts-refinement-source-agnostic.md)
(the fine OptTS/NEB source lineage is deliberately NOT persisted), [ADR-009](adr-009-process-orchestration.md)
(Rust owns file I/O), CLAUDE.md **domain rule #3** (one isolated job dir; never littered) and **rule #9**
(a post-condition that checks the result in OUR terms).

## Context

The canonical on-disk layout is `{data_dir}/jobs/<UUID>/` — one opaque UUID directory per calculation
(rule #3). That is correct for the app (stable, collision-free, crash-reconcilable) but **unreadable for
a human** who wants to share, archive, or inspect a study: `02586c8f-…/` says nothing about what it holds.
The historical workaround was a **manual rename** — copy the dir out and name it `HCN-opt/` by hand — and
that step is exactly where identity was lost: a slip swapped `HCN-opt` ↔ `HNC-opt` (constitutional isomers,
same formula CHN), and nothing caught it.

The need: **one action** that turns a job group into a self-contained, human-readable, UUID-traceable
directory tree plus a `manifest.json`, with **zero manual renaming**.

## Decision 0 — LOAD-BEARING: export is a PROJECTION; the canonical dirs and SQLite are NEVER touched

> **Export READS the canonical `<UUID>/` dirs and the SQLite rows and WRITES a fresh copy elsewhere.
> It never renames, moves, or deletes a canonical dir, and never mutates a row.** The source of truth
> stays the UUID dirs + the database; the export is a derived, throwaway artifact.

This is the sibling of ADR-019 Decision 0 (the group tree is metadata, never disk): there, *organization*
is decoupled from disk; here, the *human-readable view* is decoupled from the canonical store. Consequences:
no migration, no new column, no write into `data_dir/jobs`. The **inverted path guard** enforces the last
point — reusing `local_backend::path_is_within`, which the delete path uses to *confirm* a path is inside
the jobs root before removing it, export *refuses* a destination inside that root.

*(B12 amendment, item 2: the SI export and the seed import may INSERT into the insert-only `si_codes` table,
schema v30; no other row is written, no canonical dir touched.)*

## Decision 1 — The manifest encodes ONLY persisted structure; honest-or-absent everywhere

The manifest (`ManifestV1`) is the identity-integrity artifact. It asserts **only** what the database can
prove:

- **Order = creation order.** Jobs are ordered by `created_at` (tie-broken by id) and each gets a
  zero-padded numbered prefix (`01_…`, width = digits of the group size) so a lexical sort of the exported
  dirs equals creation order. This is labelled **creation order, NOT logical/mechanistic order** — the app
  does not persist a reaction-step ordering.
- **Structure = the group tree + pathway membership.** `group_path` is the persisted `parent_id` chain
  (root → leaf); `pathway_id` is the persisted FK; the conformer-reopt FKs
  (`source_ensemble_job_id` / `source_conformer_index`) are carried where present.
- **The fine source DAG is NOT asserted.** The OptTS/NEB/connectivity "this TS came from that scan image"
  lineage is deliberately not persisted (ADR-020). The manifest's `notes` field says so **in the artifact
  itself**, so a reader is never misled into thinking an edge was proven.
- **`computed_identity` is ALWAYS null in v1.** A bare formula stamp is blind to constitutional isomers
  (HCN/HNC = CHN) — it would give *false confidence*, the very failure export exists to remove. The real
  connectivity-based identity stamp is a deferred follow-up; until then the field is present-but-null.
- **Results are honest-or-absent.** `results` (`energy_eh`, `imaginary_count`) come from the `results`
  row, or are `null` — never a fabricated `0.0`.

## Decision 2 — A title can never escape its directory leaf

`slugify` maps a free-form job title to an fs-safe ascii leaf: only `[a-z0-9]` survive (lowercased), every
other byte — `/`, `:`, a unicode arrow, control chars, `.` — becomes a separator, runs collapse to a single
`-`, ends trimmed, empty → `"job"`. This guarantees **no path separator, no `..` traversal, no non-ascii**
in a directory name, so a title like `a/b→c` becomes the flat leaf `a-b-c` and a `"/"` never creates a
subdirectory. Directory *uniqueness* is carried by the numbered prefix, not the slug, so two identically
titled jobs (`Opt`, `Opt`) get distinct dirs (`1_opt`, `2_opt`) and neither overwrites the other.

## Decision 3 — Curated vs full, and curated omissions are RECORDED, never silent

Two copy modes:

- **Curated** (default) — copies only a **pinned allowlist** of scientific artifacts (probed from real
  COMPLETED/SCAN/NEB dirs per rule #10; see `modules/group-export.md`). The heavy/derivable files a job's
  dir also contains (`.gbw`, `.densities`, cubes, `.tmp` scratch) are **listed in the manifest's
  `files.omitted`** for that job — honest-or-absent, never dropped without a record.
- **Full** — copies the whole dir verbatim; `omitted` is empty.

A **draft/never-run** job (`job_dir` NULL) is recorded in the manifest with empty files and gets **no
directory** (no empty-dir clobber).

*(B12 amendment, item 7: a full export records a job dir's subdirectories in `files.omitted`, and a failed copy
moves to `files.failed` — "verbatim" holds for regular files.)*

## Decision 4 — Rule #9 post-condition: re-read the written manifest and check it in OUR terms

After writing `manifest.json`, export re-reads it from disk and asserts: every collected job appears
**exactly once**, every `exported_dir` is **unique**, every copied job's directory **exists on disk**, and
every uuid **resolves to a real `jobs` row**. Any mismatch fails loudly (`AppError::Internal`) rather than
leaving a plausible-but-wrong export. "Wrong" here = a dir whose name does not match its contents, or a
manifest asserting a structure the DB cannot prove — the exact failure class this unit removes.

## Boundary — what this ADR is NOT

- **No `.zip`/archive packaging** — a later unit; v1 emits a plain directory tree.
- **No `computed_identity` value** — deferred (Decision 1).
- **No source-DAG reconstruction** — the OptTS/NEB/connectivity parent→child edges are not persisted
  (ADR-020) and are not fabricated.
- **No "assign job to group at spawn time" picker** — that is a separate unit; assign-on-create already
  exists (4.7.3).
- **No migration, no new column, no canonical-dir write** — projection only.
  *(B12 amendment, item 2: the SI export and the seed import `import_si_codes` insert into their own `si_codes`
  table, schema v30 — insert-only, enforced by triggers; no other write.)*

## Amendment (2026-08-26) — a THIRD projection: explicit multi-job selection

Export now has **three** projections, all built on the same pure core and the same impure wiring:

1. **Group** (`build_manifest` / `export_group`) — a group + all its sub-groups; `source.group` names the
   root group.
2. **Single job** (`build_single_job_manifest` / `export_job`) — one job; `source.group` is the job's own
   group **if it has one, else null** (never fabricated).
3. **Explicit selection** (`build_selection_manifest` / `export_selection`) — a hand-picked, **possibly
   cross-group** set of jobs, exported to a `selected-jobs-export/` tree.

The through-line is unchanged: **honest-or-absent on `source.group`.** A selection is **not a group**, so its
manifest carries **`source.group = null` by design** (`group_id: None, group_name: None`) — fabricating a
source group for a hand-picked set (e.g. the first job's) would be the exact false-provenance failure this ADR
exists to remove. The manifest additionally carries a second note, the **`SELECTION_NOTE`**, stating in the
artifact itself that this is a selection, not a group. Per-job provenance is preserved: each job's `group_path`
is resolved against **ALL** groups (`build_selection_manifest`'s `by_id` comes from every group node, not a
subtree), so a cross-group job keeps its full path rather than silently getting an empty one.

Reuse, not reinvention: the ordering/numbering is the single extracted helper **`ordered_manifest_jobs`**
(shared by the group and selection forms — a behavior-preserving extraction from `build_manifest`); the wiring
reuses the inverted rule-#3 guard, `fresh_export_dir`, `copy_manifest_job_dirs`, and
`verify_export_postcondition` unchanged. Selection-specific input hygiene: an **empty** selection is refused
before any write, ids are **deduped on ingest** (so the post-condition's "appears exactly once" stays a second
line of defense, not the first), and an **unknown id fails loudly** (`AppError::NotFound` naming it) rather
than exporting a partial set. **No struct, schema, or migration change** — `ManifestSource.group_id`/
`group_name` were already `Option<String>` (from the single-job projection).

## Consequences

- A researcher shares/archives a study with one action; the exported tree reads as folders and the manifest
  round-trips uuid ↔ name ↔ structure.
- The manual-rename identity slip is designed out: names are derived deterministically from titles, and the
  post-condition proves name↔content↔row consistency.
- The canonical store is inert during export — rule #3, crash-reconciliation, and killpg-by-cwd untouched.
- Full/curated is a mode flag; the curated allowlist is revisitable (it is pinned from a probe, not memory).
- *(B12 amendment, item 2: the store is inert except the SI export's and seed import's inserts into `si_codes`.)*

## Amendment (2026-12-13) — B12: the SI export (stable codes, nested tree, INDEX.csv, optimised geometries)

**Status:** accepted by Anton (2026-12-14). DESIGN round 1 FAIL (two HIGH: a seed could re-issue a deleted job's
code; insert-only held by convention only), round 2 FAIL (one HIGH: an export before the seed would re-number cited
codes), round 3 PASS WITH FINDINGS (three MED, eight LOW — folded in; the N-MED-1 fork, a fully coded sibling's
prefix taken without a tick, decided by Anton as option (i), the per-unit rule in item 2). Forks F1–F10 decided by
Anton on the orchestrator's leans; the round-1 forks M7 (prefix namespace), M1 (live jobs) and M5 (`kind`) too (log
`2026-12-13 decision | B12 …`, `2026-12-14 decision | B12 …`).
Reference: the hand-made bundle the research session built by script on 2026-12-05
(`~/Documents/research/sultones/report/sultones_calculations/`, 609 jobs). Anchors at `3aa2b85`: `export_group.rs`
(`slugify` :189-211, `ordered_manifest_jobs` :307, `ManifestV1` :153-162, `HONESTY_NOTE` :165), `export.rs`
(`reject_if_in_data_dir` :26, `list_present_files` :186-200, copy :225-240, `verify_export_postcondition` :251-299,
jobs-root guard :320), `results.rs` (`read_job_results` :1445, `converged` :279, `final_geometry` :250, NEB energy
:527, scan routing :673), `parse/relaxscan.rs:73` `parse_scan_spec`, `mcp/classify.rs:22-24` `OPT_FAMILY`,
`db.rs` `results` :862-878.

### Why

The SI of a paper needs what the group export does not give: a short citable **code** per calculation
(`E2-034`), folders a reader can navigate, a one-file **index** with energies, and the **optimised geometries**
in one place. Today the export is flat (`NN_slug`), a Ukrainian title slugs to `job`, and the manifest carries
only E and n_imag. The research session built all of this by a script outside the app; it should be one action.

### Terms

- **Draft** = `status = 'draft'` (whatever `job_dir` holds). **Live** = `queued`, `running`, `cancelling`.
  **Terminal** = `completed`, `parsed`, `failed`, `cancelled`, `lost`. "Codable" = not draft. **Dirless** = a
  codable job whose `job_dir` is NULL (a run that failed before its directory was set, `local_backend.rs:488` vs
  :562; a queued job cancelled before it started). **Stale** = a job `list_stale_jobs_conn` returns
  (`reparse.rs:175-185`, `commands::reparse`'s own query; v ≤ 6 took the convergence verdict from a 64 KB tail,
  `results.rs:41-50`), labelled by its `StaleReason`.
- **Top-level unit** of an export = each direct sub-group of the exported root, plus the root itself for the
  jobs filed directly in it. A job belongs to the top-level unit whose subtree holds it.
- **Folder order** = tree pre-order from the root; inside a group, **its own jobs first** (by `created_at`, then
  id), then its sub-groups (by name in Unicode code-point order, then `created_at`, then id). It orders INDEX.csv,
  the directories' `-N` suffixes and the numbering of newly assigned codes. It is close to the sidebar's
  comparator (`src/groups/tree.ts:37-39`) but not identical (`localeCompare` vs code points).

### Decisions

1. **A fourth projection, "For SI…" (F1).** Group export gains a third button beside Curated… / Full…; it
   exports the group subtree, always with the **curated** allowlist (`.gbw`, densities, cubes omitted and
   recorded as today). The curated and full exports keep their layout; they change only by items 4, 7, 9, 10. `JOB_INFO.txt`,
   `README.txt`, `INDEX.csv` and `SI_geometries/` are SI-only.

2. **Codes are assigned once and never change (F2b) — schema v30.**
   - Table `si_codes(job_id TEXT NOT NULL PRIMARY KEY, prefix TEXT NOT NULL CHECK(length(prefix) BETWEEN 1 AND 8
     AND prefix NOT GLOB '*[^A-Z0-9]*'), number INTEGER NOT NULL CHECK(typeof(number) = 'integer' AND number >= 1
     AND number <= 999999999),
     assigned_at TEXT NOT NULL, source TEXT NOT NULL CHECK(source IN ('export','seed')), UNIQUE(prefix, number))`.
     **No FK**: a deleted job keeps its row, so its code is never reused.
   - **Insert-only is enforced by the database**, not by convention. v30 creates three triggers:
     `si_codes_no_update` (`BEFORE UPDATE ON si_codes … SELECT RAISE(ABORT, 'si_codes is insert-only')`),
     `si_codes_no_delete` (`BEFORE DELETE`, same) and `si_codes_no_conflict` (`BEFORE INSERT ON si_codes WHEN EXISTS
     (SELECT 1 FROM si_codes WHERE job_id = NEW.job_id OR (prefix = NEW.prefix AND number = NEW.number))`, its own
     message `'si_codes conflict: job or code already assigned'`).
     The third closes the conflict-clause forms: `INSERT OR REPLACE` / `REPLACE INTO` delete the conflicting row
     **without** firing delete triggers unless `recursive_triggers` is on, and `INSERT OR IGNORE` silences the
     conflict — **measured** by the DESIGN round-2 review (Python sqlite3 3.45.1: REPLACE replaces silently with
     the two triggers alone, every listed form aborts with the BEFORE INSERT one, a plain insert still passes);
     Part A repeats it as a DB test against the bundled SQLite. Belt and braces, a **source-pin test** asserts that
     every SQL text in `src-tauri/src` naming `si_codes` or one of its triggers is a plain `INSERT INTO si_codes`,
     a `SELECT`, or the v30 DDL — no `OR REPLACE`, `OR IGNORE`, `ON CONFLICT`, `UPDATE`, `DELETE`, `REPLACE INTO`,
     `DROP`, `ALTER` (precedent: `job_delete_pin_tests.rs`; like it, the pin covers literal SQL only, not SQL built
     at run time, and not `src-tauri/tests/` — the triggers are the run-time guard). Any idempotence (the seed's
     "identical row") is decided by an explicit read **before** the insert, never by a conflict clause. Negative
     controls, each red: an UPDATE, a DELETE, an `INSERT OR REPLACE` and an `INSERT OR IGNORE` against the DB, an
     `INSERT OR REPLACE` text in source, a prefix `e1`, a number 0, a number 1.5, a NULL job_id.
   - **The code** is `"{prefix}-{number:03}"` (wider above 999). A code is **global per job**: exporting a
     sub-group, or a job moved to another group later, keeps its code (identity, not location).
   - **Decision 0 is narrowed, not dropped:** an SI export and the seed import may INSERT into `si_codes`; nothing
     else in this projection writes the DB, and nothing touches `jobs`, `results`, groups or a canonical dir.
   - **Prefixes (M7, Anton: option b; MED-1 option a; N-MED-1 option i).** Upper-case only (input is upper-cased,
     then checked against `^[A-Z0-9]{1,8}$`). For new codes the export takes one prefix per top-level unit that
     holds **uncoded** codable jobs; a prefix given for a unit with no uncoded job is ignored. The backend refuses
     before any write when:
     - such a unit has no prefix;
     - **the per-unit rule fails:** a unit U may take prefix P only if U **already holds P** in coded jobs inside
       U's own subtree, **or no existing job outside U's own subtree holds P** (an `si_codes` row whose `job_id` is
       an existing job; reserved rows of deleted jobs do not count). "Outside U's subtree" includes U's siblings in
       the same export, so a fully coded sibling's prefix cannot be taken by a new unit; it subsumes M7 (jobs
       outside the exported subtree) and MED-1 (a) (a stage exported alone whose sub-groups were all coded `E4`
       continues `E4`: each sub-group holds it). A new sub-group inside a coded stage continues the stage's prefix
       only when the export runs from a level where that stage is the unit — the dialog's hint below;
     - two units take the same prefix and not every one of them already holds it.

     A `unit_id` the plan does not know is refused. The dialog's proposal per unit: the prefix most used by the
     unit's already-coded jobs (ties → the lexicographically smallest); else `"E"` + the first run of ASCII digits
     in the unit's group name, if that is ≤ 8 characters and allowed under the rule above; else no proposal (the
     user types one). Because a code is fixed at first assignment, the first SI export of a job decides its
     prefix — the dialog says "export the project root to number a whole study".
   - **A new numbering needs an explicit yes (HIGH-1).** A prefix with **no** `si_codes` row at all starts a new
     numbering at `{prefix}-001`. `si_export_plan` marks such a prefix `new: true`; `export_group_si` takes
     `new_prefixes: [String]` and refuses before any write unless every prefix that would receive its first row is
     listed there (a listed prefix that already has rows is ignored). The dialog shows, per new prefix, "E1 has no codes yet — numbering starts at E1-001. If this study
     was numbered before (a bundle, an older export), import its INDEX.csv first" and needs a tick for each. So an
     export run before the seed cannot silently re-number a cited study; the restored-backup case (below) is covered
     the same way for a prefix whose rows were all lost, and otherwise remains a documented limit.
   - **Assignment** runs in one `BEGIN IMMEDIATE` transaction **before** any file is written: re-validate the
     prefixes, then for each codable job without a row, in folder order, `number = max(number) for its prefix
     over all rows + 1` read inside that transaction, plain INSERT with `source='export'`. Within one app process
     the app and MCP share the `DbState` mutex; across two processes a concurrent writer gets SQLITE_BUSY — loud,
     the export fails, nothing half-assigned. If a later step fails, the codes stay assigned (harmless — stable
     by design).
   - **Seeding (F2 seed)** — Tauri command `import_si_codes(csv_path, dry_run)`. The file: ≤ 16 MB; UTF-8, a leading BOM
     stripped; RFC 4180; the header row must contain `code` and `job_id` (exact names after BOM strip; other
     columns ignored); fields trimmed of ASCII whitespace. A code must match `^([A-Z0-9]{1,8})-([0-9]{3,9})$`,
     have number ≥ 1, and be **canonical** — `format!("{p}-{n:03}") == code` — so `E1-01` / `E1-0001` / `E1-000`
     / `e1-001` are refused, never re-rendered to a string other than the one cited. **Atomic, all or nothing**
     (one `BEGIN IMMEDIATE`): refused — naming the first 10 — on any malformed line or code, a job_id or code twice
     in the file, a job that already has a different code, a code held by another job, a `job_id` that is not a
     canonical lower-case hyphenated UUID (`^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`), or a
     job that exists with status `draft` (a draft is never coded). A row identical to an existing one is a no-op
     (pre-checked). **A `job_id` not in `jobs` is imported anyway as a reserved row** (`source='seed'`) and reported
     (count + ids) — never skipped, so a deleted job's cited code (and the prefix's max) survive. Returns
     `{inserted, unchanged, reserved_missing_jobs, prefixes_spanning_roots}` (the last names any prefix whose
     existing jobs sit under more than one project root). **`dry_run = true`** validates and reports without
     writing; the dialog always runs it first and needs a confirmation before the real run when
     `reserved_missing_jobs > 0` (those rows are permanent). The seed does not apply the M7 namespace rule (it
     records what was already cited).
   - **A restored DB backup** older than the last SI export loses the codes assigned since; the README and the
     module page say: re-seed from the latest exported `INDEX.csv` before the next export.

3. **Nested tree, readable names (F3).** Root `{slug(root)}-si-export` (`fresh_export_dir`'s collision rule).
   Inside: `README.txt`, `INDEX.csv`, `manifest.json`, `SI_geometries/`, and one directory per group, nested as the
   tree, named `slug(name)` cut to 60 bytes (at the last `-` within the first 61 bytes, else hard at 60 — the slug
   is ASCII, so this never splits a character and never empties it); siblings are named in folder order and a
   collision takes the **smallest N ≥ 2** such that `slug-N` is neither a sibling's slug nor a name already
   assigned to an earlier sibling. A job's directory: `{code}_{slug(title)}_{first 8 of id}`, the slug part cut
   the same way. A dirless or live job gets no directory (item 7). Invariant: a slug contains only `[a-z0-9-]` — no `_`, `.`, `/`, upper
   case — never empty, so it can never equal a job directory (`{code}_…`, upper case + `_`), `SI_geometries`, a
   root file, or `..`. A draft gets no code and no directory (in the manifest, not in INDEX.csv).

4. **Transliteration inside `slugify`, every export (F3).** Before the ASCII filter, `slugify` maps:
   - Ukrainian by the 2010 national table (Cabinet of Ministers Resolution No. 55, 27 Jan 2010): а a, б b, в v,
     г h, ґ g, д d, е e, є ye/ie, ж zh, з z, и y, і i, ї yi/i, й y/i, к k, л l, м m, н n, о o, п p, р r, с s, т t,
     у u, ф f, х kh, ц ts, ч ch, ш sh, щ shch, ь —, ю yu/iu, я ya/ia; the first form at a **word start**, the
     second elsewhere; `зг` → `zgh`. **Word start** = the start of the string, or after a character that is
     neither a letter nor an apostrophe (U+0027, U+2019, U+02BC); a digit counts as not-a-letter (`4я` → `4ya`).
     The apostrophe and `ь` are **deleted** (not turned into a separator): `Знам'янка` → `znamianka`. The tests are
     the spec, with the bundle's own names: `переранжування` → `pereranzhuvannia`, `естер` → `ester`,
     `кінці` → `kintsi`.
   - Russian-only letters: ы y, э e, ё io, ъ deleted. Sub-/superscript digits → digits. Greek letters → names
     (α alpha, β beta, γ gamma, δ/Δ delta, π pi, σ sigma, μ and µ (U+00B5) mu, …, a pinned table).
   - Then today's filter: `[a-z0-9]` survive, the rest becomes `-`, runs collapse, ends trimmed, empty → `job`.
     `TI·K⁺(DMF)₂-H16` → `ti-k-dmf-2-h16`. Decision 2 holds unchanged (ASCII leaf, no separator, no `..`).

5. **`INDEX.csv` (F5).** UTF-8 with BOM, RFC 4180 (a field holding `,` `"` CR or LF is quoted, `"` doubled), CRLF.
   A free-text field (`title`, `group`, `method`) starting with `=` `+` `-` `@` or `'` is prefixed with one `'`
   (spreadsheet formula injection; guarding a leading `'` too keeps it reversible); numeric fields are never
   touched (`E_Eh` is negative); `JOB_INFO.txt` and the xyz are plain text and not guarded. The round-trip check
   (item 10) compares the written field with the guard applied to the source. Columns, units in the names (rule #11): `code, job_id, title, group, status,
   method, E_Eh, G_Eh, H_Eh, ZPE_Eh, T_K, n_imag, converged, constrained, kind, created_utc, completed_utc, path,
   files`. One row per codable job, in folder order.
   - `method` = every `!` line of `input_content`, `!` stripped, trimmed, joined by one space.
   - `group` = the group path from the exported root's own name, joined by ` / `.
   - `E_Eh`, `G_Eh`, `H_Eh`, `ZPE_Eh` = the `results` columns `final_energy_eh`, `free_energy_g_eh`,
     `enthalpy_h_eh`, `zpe_eh`; `T_K` = `data_json` `thermochemistry.temperature_k`; written in Rust's shortest
     round-trip form (`{}` of `f64`); NULL → empty field, never `0`. What `E_Eh` is per job type (the parser's
     choice) is stated in the README: an optimisation's final energy; a single point's or a Freq-only job's energy
     of its geometry; a NEB's located-TS energy (`results.rs:527`); a 1-D scan's last point; empty for a 2-D scan
     (a results row with no energy), GOAT and SOLVATOR (no results row).
   - `n_imag` = `results.imaginary_count`; `converged` = `data_json` `converged`: `true`/`false`/empty;
     `constrained` = `%geom` holds a `Constraints` block; `kind` per item 6. Every keyword test here and in item 6
     (`OptTS`, `IRC`, `MD`, `%irc`, `%md`, `Constraints`) is a **whole-token, case-insensitive** match, the
     tokenizer `input_has_neb` already uses (`results.rs:1009-1020`).
   - `created_utc` = `jobs.created_at`; `completed_utc` = `jobs.completed_at` (the app's observation; the A10 run
     pair is not this column).
   - `path` = the job directory relative to the export root (empty for a live or dirless job, item 7); `files` =
     the count of ORCA artifacts copied (not `JOB_INFO.txt`).
   - A stale job's row is written from what is stored; item 6 handles its geometry.

6. **`SI_geometries/` (F4, M4).** Qualifies: status `parsed`, `data_json` `converged == true`, a non-empty
   `final_geometry`, and not IRC / MD. The parser already gives no verdict to a scan (`converged` None,
   `results.rs:481`), a NEB (None, :541), GOAT and SOLVATOR (no results row, :689/:701), so the **stored verdict**
   carries the selection and no Opt keyword list can silently drop a `! COpt` or `NormalOpt` job. IRC / MD:
   a whole-token `IRC` / `MD` on a `!` line, or a `%irc` / `%md` block (new pure predicates). Belt and braces: a
   `parse_scan_spec` hit (`parse/relaxscan.rs:73`) or `input_has_neb` / `input_is_goat` also excludes.
   - **`kind` (M5, Anton): the search requested, not a verified character** — for every qualifying job, `ts` when
     a `!` line has `OptTS`, else `min` (so a `! COpt` job is `min`, not empty); empty for a job that does not
     qualify. The README says: "kind is the search requested,
     not verified — check n_imag; geometries with constrained=true are not stationary points".
   - Constrained optimisations are included and flagged; no-Freq jobs included with `n_imag` empty.
   - **Stale results (MED-4).** A stale job has no trustworthy stored verdict, so it can silently fail to
     qualify. `si_export_plan` lists the stale jobs in the subtree; `export_group_si` refuses while any exists
     unless called with `allow_stale = true` (the dialog offers "Re-parse first" or "Export anyway"); with it, the
     README lists, by code and `StaleReason`, every stale job that has **no** xyz in `SI_geometries/` as "not
     assessed for SI_geometries (results from an older parser)". A stale job that qualified is not listed there.
   - File `{code}_{slug(title)}_{job id}.xyz` (slug cut as in item 3); line 2 = `{code} job:{uuid} (Å) kind={kind}
     constrained={true|false} E_Eh={…|NA} G_Eh={…|NA} n_imag={…|NA}`; coordinates `{element} {x:.8} {y:.8} {z:.8}`
     in Å — the stored `final_geometry` (Å at the parser boundary, rule #11). SOLVATOR clusters are out of scope.

7. **Live jobs and copy failures (M1, Anton).**
   - **SI export:** a live job gets a code and an INDEX row with its status, **no directory and no files**
     (`path`/`files` empty; manifest `exported_dir` null, `files.included` empty, `files.skipped_live = true`). A
     dirless job likewise (`files.no_job_dir = true`). A terminal job's curated files are copied; a copy error
     fails the export.
   - **Curated / full exports:** a live job's files are copied best-effort; a file that vanished or failed **moves
     from `files.included` to the new `files.failed`** (name + error), not fatal. A **terminal** job's copy error
     fails the export (today `let _ = std::fs::copy` drops it, `export.rs:240`). Every export therefore builds its
     manifest from the copy's outcome and writes it **after** the copy (today it is built before, `export.rs:339`
     vs :348). In both modes a non-regular entry of the job dir is recorded in `files.omitted` instead of being
     dropped silently (`list_present_files`, `export.rs:188-200`): a subdirectory as `name/`, any other
     non-regular entry by its name.
   - After each copy, the destination's size must equal the byte count `fs::copy` returned (not a fresh stat of
     a source that may be growing).

8. **`JOB_INFO.txt` and `README.txt`, English (F6, F7, M10).** Each copied job directory gets `JOB_INFO.txt`
   (`key: value` lines, the same values and formatting as the job's INDEX row, plus the group path; `input.inp`
   is copied whole). The root `README.txt` states the layout, the columns and units, what `E_Eh` means per job
   type, the code rule (assigned once, never reused; re-seed after restoring an old DB), `kind` per item 6, and of
   G only: "`G_Eh` is ORCA's `freeEnergyG` from the last `$THERMOCHEMISTRY_Energies` block of
   `input.property.txt`, at `T_K`. OrcaStudio applies no correction of its own; which reference state ORCA's value
   refers to is not stated here." No claim about qRRHO, its cut-off or the pressure (rule #10; B11's prober).

9. **Manifest (F8, M9).** Curated/full stay `manifest_version: 1` (`ManifestV1`), gaining optional
   `results.zpe_eh`, `enthalpy_h_eh`, `free_energy_g_eh` and `files.failed` (serde defaults; absent → None/empty).
   The SI export writes a separate type `ManifestV2` (`manifest_version: 2`) = every `ManifestV1` field (including
   the three new `results` fields), with these changes: `exported_dir: Option<String>` (a relative path with `/`;
   null for a draft, a live or a dirless job), plus `code: Option<String>` (null for a draft), `kind:
   Option<String>`, `constrained: bool`, `results.temperature_k`, `results.converged`, `files.skipped_live`,
   `files.no_job_dir`. Its `notes` are exactly these two, replacing `HONESTY_NOTE`, verbatim:
   (1) "Order = folder order: the group tree from the export root, a group's own jobs (by creation time) before its
   sub-groups (by name). Structure = group tree + pathway membership. The fine OptTS/NEB/connectivity source
   lineage is not persisted and is NOT asserted here." (2) "Codes are assigned once and never reused; a code names
   a calculation, not a folder." The SI post-condition parses `ManifestV2`; v1's parses `ManifestV1`.

10. **Post-conditions, rule #9 (F9, M2, M3).** Each with a negative control that shows it bites — including the
    existing `verify_export_postcondition` (none today: drop a job dir → red).
    - **Every export:** each `included` file exists at the destination with the copied byte count; for v2 also
      group directories unique per parent.
    - **SI export:** re-read `INDEX.csv` and parse it back (RFC 4180): the header exact; one row per codable job;
      codes unique and each equal to its `si_codes` row **re-read from the DB**; `path` empty iff the job is live
      or dirless, else an existing directory whose name starts with `{code}_`; and **every column round-trips**:
      each of `E_Eh`, `G_Eh`, `H_Eh`, `ZPE_Eh`, `T_K` parses back **bit-identical** to its source and is empty iff
      the source is NULL; every other column (`job_id`, `title`, `group`, `status`, `method`, `n_imag`,
      `converged`, `constrained`, `kind`, `created_utc`, `completed_utc`, `files`) equals its source, the free-text
      ones with the guard applied to the source. The same for every `JOB_INFO.txt` and every xyz line 2. Each xyz: atom count,
      element order and every coordinate within 1e-8 Å of the stored `final_geometry` (`{:.8}` rounds ≤ 5e-9).
      This catches a **writer-side** unit or format error; a unit missed at the parser boundary would sit on both
      sides — that guard stays the readers' own post-condition (rule #11). Every job qualifying under item 6 has
      exactly one xyz, no other job has one.
    - **SI export, the DB side (N-MED-3).** The files are written from a snapshot read under the `DbState` lock,
      which is released for the copy. The post-condition re-takes the lock and re-reads `si_codes`, the jobs'
      existence and their `results` rows; the codes must equal the written ones, and every other field is compared
      with the snapshot. A job deleted, or re-parsed, while the copy ran fails the export loudly (the written files
      describe the snapshot, not the DB) — the user re-runs it.
    - **Guards:** the SI command applies the jobs-root guard (`export.rs:320`) **and** `reject_if_in_data_dir`
      (`export.rs:26`; the group export lacks it today — pre-existing, fixed here for SI only).

11. **No zip (F10)** — the Boundary stands.

### Commands (Part A)

- `si_export_plan(group_id) -> SiPlan` (read-only, advisory): per top-level unit — group id/name, codable jobs,
  already coded, uncoded, the proposal (or none) and why, whether each candidate prefix is allowed (item 2) and whether it is
  `new`; the stale jobs in the subtree. The counts are recomputed inside the export's transaction.
- `export_group_si(group_id, dest_parent, prefixes: {unit_id → prefix}, new_prefixes: [String], allow_stale: bool)
  -> ExportReport` — re-validates everything in items 2 and 6 and refuses before any write; `unit_id` = the group
  id, the root's own id for its direct jobs. The `DbState` lock is held to read the rows and assign the codes, and
  released before the files are copied (the copy reads only the canonical dirs).
- `import_si_codes(csv_path, dry_run: bool) -> SeedReport` (item 2).
- All return `Result<T, AppError>`.

**Part B additions (2026-12-14, Anton: forks P1 option a, P2 yes):**

- `si_check_prefix(group_id, unit_id, typed) -> PrefixCheck` — read-only: normalises `typed` (item 2: upper-case,
  `^[A-Z0-9]{1,8}$`) and answers, for that unit of that export, whether the per-unit rule allows it, why not (the
  holding job's code and group path when a job outside the unit holds it — `check_candidate` gives only the job id,
  so the command reads the code from `si_codes` and the group path from `jobs`; the export's `PrefixHeldOutside`
  refusal names the code too), and whether it is `new`. It applies the same rule as `export_group_si`
  (`check_candidate` → `may_take`), so both give the same answer on the same database state. The state can change
  between the check and the export (a seed, a job moved or deleted); the export then refuses before any write, and
  the dialog shows that refusal verbatim and reloads the plan. The dialog shows a prefix field, and calls
  `si_check_prefix`, only for units with `uncoded > 0` (a prefix for a fully coded unit is ignored, item 2).
  The equal-prefix rule across units (Anton, fork P3 option a): the dialog checks it from `SiPlan` (`UnitPlan.held`)
  and only **warns** — it never disables Export on it; the export's `PrefixShared` refusal is authoritative and shown
  verbatim. A simplified TS copy that drifts from the backend can then never block a valid export. (Rejected for now:
  a whole-form read-only `si_check_prefixes` running `plan_new_codes` without the insert — revisit if the TS rule
  grows.) The dialog's Export button is disabled (Anton, 2026-12-14, keeping the implementer's gate) until every new
  prefix has its tick, every unit with `uncoded > 0` has a prefix, every typed prefix's `si_check_prefix` answer is in
  and allowed (not pending, not failed), when the subtree has stale jobs, "Export anyway" is chosen, and no SI export,
  code import or dialog re-parse is running — each is either the backend's own answer or the user's choice on backend
  data (`new`, the stale list), never a TS copy of a rule; the equal-prefix warning never gates.
- `export_group_si` and `import_si_codes` run **off the IPC thread** (`async` + `spawn_blocking`, the
  `reparse_stale_jobs` pattern, `reparse.rs:394-406`) under **one shared run flag** for the SI export and the seed
  (`BulkRunGuard` with its own static and a caller-supplied message); a second call is refused while one runs, not
  queued. `reparse_stale_jobs` is not excluded in the backend — a re-parse during the copy fails N-MED-3 loudly (one
  of several `results` writers; the loud failure and a re-run are the design); the dialog disables Export while the
  re-parse it started runs. Lock scope: held to read and assign; released for the copy; re-taken for the DB-side
  comparison (N-MED-3) and **released before the files are read back** (the files are checked against the snapshot,
  not the DB, so this does not weaken N-MED-3 and keeps IPC calls from queueing behind the read-back). The dialog
  shows the run as busy and cannot start a second one. If the dialog is closed or the webview reloads, the run
  continues; reopening shows "an SI export is running" until it ends. After an app exit mid-run a partial
  `…-si-export` directory may remain and must be deleted by hand; codes already assigned stay (item 2).

### Not in scope

The B11 profile table and its corrections (1 atm → 1 M, solvent standard state, qRRHO); `KEY_POINTS.csv`; SOLVATOR
cluster geometries; the selection and single-job projections (unchanged except items 4, 7, 9, 10); `computed_identity`
(still null); `path_is_within` failing open for a destination that does not exist (`local_backend.rs:728-733`,
pre-existing, noted).

### Units of work

- **Part A (Rust, pure + tested):** v30 (`si_codes` + triggers + CHECKs; migration test: v29 → v30 keeps every row
  and is idempotent); the source-pin test; transliteration; the SI core (assignment, tree, INDEX writer + reader,
  qualification + `kind`, xyz, JOB_INFO, README, ManifestV2); the three commands; items 7 and 10 for every export.
  The real DB migrates when Anton next runs the app (back it up first).
- **Part B (UI):** `si_check_prefix`, the async run (Commands above), and the "For SI…" dialog (prefixes per unit from `si_export_plan`, upper-cased and validated by `si_check_prefix`, the
  coded/uncoded counts, the namespace warning, "export the project root" hint, "Import codes from INDEX.csv…" with
  its report, folder picker, result message).
- **Live gate (Anton):** seed from the bundle's INDEX.csv; export the sultones project; compare **codes, job ids and
  the optimised-geometry list** with the bundle — not paths: the bundle's folders are hand-named English
  (`E1_minima_Dieckmann`), its job dirs keep case, its xyz names carry no code. Expected: `E1-001` … `E4-261`
  unchanged, the jobs added since coded after them; the chemistry gate on `kind` / `constrained`.

### Propagation (rides with Part A)

`wiki/modules/group-export.md` — the fourth projection; its "no migration / no new column / rows untouched" claims
(:108, :129, :169) now read "except the SI export's insert-only `si_codes`"; and the drift found by the explorer:
"directory tree" for the flat layout, the claimed type inference that does not exist, full mode dropping
subdirectories silently, `input.xyz` called "input geometry" at `wiki/modules/group-export.md:58` though it is the
final geometry (`wiki/orca/parse-sources.md:206`). `wiki/modules/tauri-core.md` (v30). `wiki/index.md`: the ADR-021
line and the group-export module line (:75 "SQLite never touched"). In this ADR: one-line pointers to this
amendment under Decision 0 and Consequences ("never mutates a row" → item 2), Decision 3 ("copies the whole dir
verbatim" → item 7) and the Boundary ("No migration, no new column" → item 2, naming `import_si_codes` too) — done
at acceptance. ROADMAP's B12 marker moves at the milestone.
