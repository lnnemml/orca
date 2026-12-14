# Module: group export

**What it is.** A first-class "Export…" action on a job group that **projects** the group (and all its
sub-groups) onto a self-contained, human-readable, UUID-traceable export directory plus a `manifest.json`.
Four projections share the machinery: the **group** export (Curated / Full) and its single-job and
multi-job-selection siblings write **one flat level** of numbered job directories (`01_hcn-opt/`, …); the
**SI** export ("For SI…", below) writes a **nested** tree, one directory per group.
The canonical `{data_dir}/jobs/<UUID>/` dirs and the SQLite rows are the source of truth and are **never
touched** — export reads them and writes a fresh copy elsewhere — except the SI export's and the seed
import's inserts into the insert-only `si_codes` table (schema v30, "Stable SI codes" below). Design: [ADR-021](../architecture/adr-021-group-export-projection.md).
Relates to [groups](groups.md) (the tree it exports) and [groups-ui](groups-ui.md) (the sidebar it hangs off).

**Status:** landed (Phase 4.7 unit 4.7.5, 2026-08-14). The SI export (ADR-021 B12 amendment) is in place —
its four commands and the "For SI…" dialog below.

## Shape

- **Pure core** — `src-tauri/src/commands/export_group.rs`. No fs, no DB, no clock. Owns the naming rules,
  the manifest structs, the curated allowlist, and `build_manifest` (pure over in-memory rows). Exhaustively
  unit-tested and deterministic (`exported_at` is injected, not read from a clock).
- **Impure wiring** — `src-tauri/src/commands/export.rs`, the `export_group` Tauri command + its testable
  `export_group_conn` core: DB reads, the dir listing, the copy, and the post-condition.
- **Frontend** — `src/export/save.ts` `exportGroup(groupId, mode)` (folder picker → `invoke`), wired to a
  per-group inline Curated/Full chooser in `src/groups/GroupSidebar.tsx`; a native `message()` dialog reports
  the export path.
- **The SI export** — the pure core `commands/si_export.rs` (+ `si_export/{layout,classify,plan,text,
  manifest,verify}.rs`) and the wiring `commands/si_export_run.rs` (`si_export_plan`, `si_check_prefix`,
  `export_group_si`); the codes in `commands/si_codes.rs` + `si_codes_store.rs` (`import_si_codes`); the
  dialog `src/export/SiExportDialog.tsx` over the pure `src/export/si-dialog.ts` and the run store
  `src/export/si-run.ts`. See "The SI export" and "The "For SI…" dialog" below.

## The projection

1. Resolve the group **plus all descendant sub-groups** (a bounded downward `parent_id` walk, mirroring the
   cycle-safe walk in `commands/groups.rs`). A missing group is `NotFound`.
2. Collect every job whose `group_id` is in that set (a job lives in exactly one group — ADR-019). Each job's
   canonical dir is listed for its present files; a **draft/never-run** job (`job_dir` NULL) contributes a
   manifest entry with empty files and **no directory**.
3. `build_manifest` orders jobs by `created_at` (tie-broken by id), assigns `exported_dir =
   "{numbered_prefix}_{slug}"`, fills structure from persisted FKs only, and partitions each job's files into
   `included`/`omitted` for the copy mode.
4. Create a **fresh** export root under the chosen destination (`{group-slug}-export`, timestamp-and-counter
   disambiguated if the name exists — never clobber a prior export).
5. Copy each job's `included` files into its `exported_dir` (a job with a `job_dir`; a draft without one
   gets no directory) — see "Copy outcomes" below — then write `manifest.json`, **after** the copy, so it
   records what arrived.
6. **Rule #9 post-condition:** re-read the written `manifest.json` and assert every collected job appears
   exactly once, every `exported_dir` is unique, every copied dir exists on disk **with each `included` file
   at the byte count the copy returned**, and every uuid resolves to a real `jobs` row. Any mismatch fails
   loudly (`the_postcondition_checks_each_copied_dir_and_byte_count` shows both checks bite).

## Copy outcomes (every export — ADR-021 B12 amendment, items 7 and 10)

One copy, `export::copy_job_files`, serves all four projections:

- After each `fs::copy`, the destination's size must equal the byte count `fs::copy` returned (not a fresh
  stat of a source that may still be growing).
- A file that fails — vanished, unreadable, a short copy — **fails the export when the job is terminal**
  (`completed`, `parsed`, `failed`, `cancelled`, `lost`: its files are its record), and otherwise (a live
  job still writing; a draft) **moves from `files.included` to `files.failed`** with its error. A terminal
  job whose `job_dir` names a directory that is gone fails the export the same way (recorded as `.` for a
  live job).
- The manifest is built from the copy's outcome: `included` is exactly the files that arrived.
- A job dir's **non-regular entries** are recorded in `files.omitted` in **both** modes, never dropped: a
  subdirectory as `name/`, any other non-regular entry (a symlink, a socket) by its name. Full mode
  therefore copies every regular file and lists the subdirectories it did not copy.

## Naming rules (pure)

- **`slugify(title)`** — first **transliterates** (`commands/transliterate.rs`, ADR-021 B12 amendment
  item 4), then only `[a-z0-9]` survive (lowercased); every other byte (`/`, `:`, unicode arrows,
  control, `.`, whitespace) becomes a separator, runs collapse to a single `-`, ends trimmed, empty → `"job"`.
  The transliteration, pinned: Ukrainian by the 2010 national table (Cabinet of Ministers Resolution
  No. 55) — є ye/ie, ї yi/i, й y/i, ю yu/iu, я ya/ia take the first form at a **word start** (the start of
  the text, or after a character that is neither a letter nor an apostrophe — so a digit starts a word:
  `4я` → `4ya`), `зг` → `zgh`, the soft sign ь and the apostrophes (U+0027, U+2019, U+02BC) **deleted**,
  not turned into a separator (`Знам'янка` → `znamianka`, and an ASCII title's `it's` → `its`); the
  Russian-only letters ы y, э e, ё io, ъ deleted; sub- and superscript digits → digits; Greek letters →
  their names (α alpha … ω omega, ς sigma, µ U+00B5 mu). Upper case maps like lower case. So
  `переранжування` → `pereranzhuvannia`, `естер` → `ester`, `кінці` → `kintsi`, `TI·K⁺(DMF)₂-H16` →
  `ti-k-dmf-2-h16`. The leaf guarantees are unchanged (`slugify_output_is_always_a_safe_ascii_leaf`
  checks `[a-z0-9-]`, non-empty, no leading, trailing or doubled `-` over 5000 generated titles).
  Guarantees no path separator, no `..`, no non-ascii in a leaf. `a/b→c` → `a-b-c`; `../../etc/passwd` →
  `etc-passwd`. Directory uniqueness is carried by the prefix, so identical titles never collide.
- **`numbered_prefix(index, group_size)`** — 1-based, zero-padded to `len(str(group_size))`, so a lexical
  sort of the dirs equals creation order (`01_…`, `02_…`, … `10_…`, not `1_`, `10_`, `2_`).

## The curated allowlist (pinned from a probe — rule #10)

`ls -a` was run against real COMPLETED, SCAN, and NEB job dirs before pinning, so the globs match actual
filenames (not memory). The globs live in **one list**, `ARTIFACT_PATTERNS` in `src-tauri/src/artifacts.rs`,
which also drives the remote download's rsync filter (ADR-024 o item 6, [execution-backends](execution-backends.md)):
`curated_match(filename)` is `artifacts::is_artifact(filename)`, a leaf-name glob match over that list
(`*`, `?`, `[0-9]` classes, rsync's meaning). A test keeps the old hand-written matcher as an oracle and
asserts the list gives the same answer on every edge-case name (except the deliberate GOAT and SOLVATOR additions below), and a real-rsync parity test asserts the
curated export and the download take the same files. The list selects:

- **Exact:** `input.inp`, `output.out`, `input.xyz`, `.exit_code` (the run, its log, the **final** geometry —
  ORCA writes `input.xyz` as one frame, the last structure, [parse-sources](../orca/parse-sources.md) — and the
  completion marker, rule #6).
- **Suffix:** `*.property.txt` (the authoritative results artifact; also catches fragment outputs like
  `input_atom53.property.txt`), `*.hess`, `*_trj.xyz` (all trajectory artifacts — subsumes `*_MEP_trj.xyz`,
  `input_MEP_ALL_trj.xyz`, `input_initial_path_trj.xyz`), `*.NEB.log`, `*.final.interp`, `*_converged.xyz`.
- **Special:** `*.relaxscan*.dat` (relaxed-scan curve), `input.[0-9]*.xyz` (per-step scan geometries
  `input.001.xyz` … — requires the digit, so `input.xyz` is matched only by the exact rule).
- **GOAT:** `*.finalensemble.xyz` — the conformer ensemble `read_job_ensemble` reads. It joined the list on
  2026-10-05 (Anton) so a remote GOAT job downloads it, and so a curated export includes it too; the
  legacy-oracle test names it as the one intended difference from the old allowlist.
- **SOLVATOR:** `input.solvator*.xyz` — a SOLVATOR run's cluster (`input.solvator.xyz`) and solvent build
  (`input.solvator.solventbuild.xyz`), joined 2026-12-05 so a remote SOLVATOR job brings its cluster down;
  the legacy-oracle test lists both names as intended differences ([solvator](../orca/solvator.md)).

**Rule applied to `*_converged.xyz`, not `*_NEB-TS_converged.xyz`:** curated **never discards a
converged/final geometry**, so a NEB-CI run's `input_NEB-CI_converged.xyz` (the located TS) is exported, not
relegated to `omitted`. Nothing scratch ends in `_converged.xyz`.

Everything a job dir also holds — `.gbw`, `.densities`/`.densitiesinfo`, `orbital.*.cube`, `.tmp` scratch,
`stderr.log`, `input.allxyz`, `input.interp` — is **not** curated and is recorded in `files.omitted` (honest-
or-absent), never silently dropped. **Full** mode copies every regular file; its `omitted` lists only the
non-regular entries (subdirectories as `name/`).

## Manifest schema (`ManifestV1`)

```json
{ "manifest_version": 1, "exported_at": "…", "copy_mode": "curated" | "full",
  "source": { "group_id": "…", "group_name": "…" },
  "jobs": [ { "exported_dir": "01_hcn-opt", "uuid": "…", "display_name": "HCN opt",
              "job_type": null, "status": "parsed", "created_at": "…",
              "group_path": ["HCN reduction", "si-face"], "pathway_id": null,
              "lineage": { "source_ensemble_job_id": null, "source_conformer_index": null },
              "results": { "energy_eh": -93.42, "imaginary_count": 0,
                           "zpe_eh": …, "enthalpy_h_eh": …, "free_energy_g_eh": … },
              "files": { "included": [ … ], "omitted": [ "input.gbw", "scratch/", … ], "failed": [ ] },
              "computed_identity": null } ],
  "notes": [ "Order = job creation order; structure = group tree + pathway membership. The fine
              OptTS/NEB/connectivity source lineage is not persisted and is NOT asserted here." ] }
```

Honesty invariants baked into the schema: `job_type` is **always null in v1** (there is no `job_type`
column, and a guessed type is the identity-mislabel error this unit removes; nothing in the app infers a
type — a person reading the export can tell it from the copied `input.inp` and `imaginary_count`); `results` is `null` when unparsed (never `0.0`);
`computed_identity` is **always null in v1** (a formula stamp is blind to constitutional isomers — the
connectivity stamp is a follow-up); the `notes` line states the source DAG is not asserted. No field uses
`skip_serializing_if`, so a null field appears as JSON `null` (present, not omitted) — the post-condition
re-reads this file. The three thermochemistry results and `files.failed` (B12 amendment, item 9) carry
`serde(default)`, so a manifest written before them still parses
(`an_old_manifest_without_the_new_fields_still_parses`).

## Guards & quirks

- **Inverted path guard** — reuses `local_backend::path_is_within`; export **refuses** a destination inside
  `data_dir/jobs` (the delete path uses the same function to *confirm* a path is inside before removing it).
  The SI export also refuses anything under the app data directory (`reject_if_under_app_root`, the guard
  the text exports use); the group, single-job and selection exports do not have that second guard.
- **No migration, no new column, no canonical-dir write** — projection only, except the SI export's and
  seed import's insert-only `si_codes` (schema v30).
- **Timestamps** come from SQLite (`datetime('now')` / `strftime`), matching the app's `created_at` format,
  so no new date/time dependency was added.
- **Copy outcomes** — see above: fatal for a terminal job, recorded in `files.failed` otherwise.

## Single-job export — the sibling (`export_job`)

Exporting ONE open job reuses this exact machinery, minus the group tree. `export_job(job_id, dest_parent,
copy_mode)` (a testable `export_job_conn` core, mirroring `export_group_conn`) reads the one `jobs` row + its
`results` row, then reuses the **same** `reject_if_in_data_dir`/`path_is_within` guard, `fresh_export_dir`,
the shared `copy_manifest_job_dirs` copy loop, and `verify_export_postcondition` (one job). The export dir is
**named after the job** — `{slug(title)}-export/{slug(title)}/…` — with **no numeric prefix** (a lone job needs
no ordinal). The manifest is `build_single_job_manifest` (the pure sibling of `build_manifest`, sharing the
`manifest_job_entry` per-job construction), still a `ManifestV1`.

- **`source.group` is nullable for the single-job case.** `ManifestSource.group_id`/`group_name` are now
  `Option<String>`: a grouped job names its own group, an **ungrouped** job carries `null` — never a fabricated
  group (honest-or-absent). A group export always fills `Some(...)`, which serializes to the same bare string,
  so a group manifest's JSON is **byte-identical** and `verify_export_postcondition` is reused unchanged.
- Same invariants as the group export: curated omissions recorded (not dropped), a draft/never-run job
  (`job_dir` NULL) is a manifest entry with no artifact dir, the canonical `<UUID>/` dir + DB rows are untouched,
  no migration (the SI export's and seed import's insert-only `si_codes` aside). UI: an **"Export Folder…"** action beside "Open Folder" on the job detail screen, with the same
  Curated/Full chooser and the path toast (`src/export/save.ts` `exportJob`).

## Multi-job selection export — the third projection (`export_selection`)

Exporting an **explicit, possibly cross-group set of hand-picked jobs** — the third export projection beside
the group and single-job forms. Driven from a Jobs-view multi-select (see [groups-ui](groups-ui.md)); the pure
core is `build_selection_manifest`, the impure wiring is `export_selection_conn` + the `export_selection`
Tauri command. A selection is **not a group**, so two identity-critical things differ from the group export
(both live in `build_selection_manifest`, the exact failure ADR-021 exists to remove):

- **`source.group` is null by design.** `ManifestSource { group_id: None, group_name: None }` — never the
  first job's group. Fabricating a source group for a hand-picked set is false provenance; the manifest also
  carries a second note, the **`SELECTION_NOTE`**, stating in the artifact itself that this is a selection, not
  a group, and that `source.group` is null by design. (A selection manifest therefore has **two** notes —
  `HONESTY_NOTE` + `SELECTION_NOTE` — where a group/single-job manifest has only the `HONESTY_NOTE`.)
- **Each job's `group_path` resolves against ALL groups**, not a subtree. `build_selection_manifest` builds
  its `by_id` map from `all_group_nodes(conn)` (`SELECT id, name, parent_id FROM groups`), so a job in ANY
  group keeps its full `group_path`. A subtree-scoped lookup would silently leave a cross-group job's
  `group_path` empty — losing its real provenance (the negative control in
  `selection_resolves_each_group_path_against_all_groups`).

Ordering/numbering are the **same** as the group export: both `build_manifest` and `build_selection_manifest`
go through the single extracted helper **`ordered_manifest_jobs(jobs, results, by_id, copy_mode)`** (the
`created_at`-asc / id-tiebreak sort + `numbered_prefix` + `manifest_job_entry` loop), so a selection's dirs are
`1_…`/`2_…`/… in creation order exactly like a group.

Wiring (`export_selection_conn`, mirroring `export_group_conn`) reuses the group machinery unchanged — the
inverted rule-#3 guard, `fresh_export_dir`, `copy_manifest_job_dirs`, `verify_export_postcondition`:

- **Root is `selected-jobs-export/`** — `fresh_export_dir(dest_parent, "selected jobs", stamp)` (never-clobber
  as usual).
- **Empty selection → `Err`** (`AppError::Internal`) **before any write** — a selection is a caller error, not
  an empty export; nothing is created under the destination.
- **Unknown id → `AppError::NotFound` naming the missing id(s).** `fetch_jobs_by_ids` **dedups the ids on
  ingest** (a repeated id exports exactly once — the post-condition's "appears exactly once" is the second
  line, not the first), runs `WHERE id IN (…)` over `JOB_EXPORT_COLUMNS`, fills `present_files`, and fails
  loudly if any distinct requested id resolved to no row (no partial export).
- Same invariants otherwise: curated omissions recorded, draft/never-run job is a manifest entry with no dir,
  canonical dirs + rows untouched, no migration/struct/schema change (the SI export's and seed import's
  insert-only `si_codes` aside).

## Stable SI codes (`si_codes`, schema v30 — ADR-021 B12 amendment, item 2)

Every calculation an SI cites gets a short code, `"{prefix}-{number:03}"` (`E2-034`; wider above 999,
`E1-1000`). A code is **assigned once and never changes or is reissued**: it names a calculation, not a
folder, so exporting a sub-group or moving a job to another group keeps it. The table and its three
insert-only triggers are described in [tauri-core](tauri-core.md) (v30); its writers are the seed
import (below) and the SI export's assignment, both through one plain `INSERT` in
`commands/si_codes_store.rs`. A deleted job's row stays as a **reserved** row, so its code — and its
prefix's maximum — survive.

**The pure core** (`commands/si_codes.rs`, no DB, no fs): `Prefix` (1–8 of `[A-Z0-9]`; `normalise`
upper-cases ASCII only, so `ß` cannot become `SS`), `SiCode` (`parse_canonical` accepts only the spelling
`Display` renders: `E1-01`, `E1-0001`, `E1-000`, `e1-001` are refused), and the rules over the export's
**top-level units** (`SiUnit`) — the root, holding **its direct jobs only**, and each direct sub-group of
the root, holding **its whole subtree**; each unit's jobs in folder order. A job is in exactly one unit:
`check_disjoint` refuses a job listed in two (`SiRefusal::JobInTwoUnits`) — otherwise a root unit given its
whole subtree would "hold" every sub-group's prefix.

- **`plan_new_codes(units, stored, prefixes, new_prefixes)`** — refuses before any write, in this order,
  each refusal (`SiRefusal`) naming the unit or the prefix: a job in two units; an unknown `unit_id`; a unit with uncoded
  codable jobs and no prefix; a malformed prefix; **the per-unit rule** (U may take P only if U already
  holds P in a coded job of its own subtree, or no existing job outside U's subtree holds P — a sibling
  is outside, a reserved row holds nothing); two units on one prefix when not every one already holds it;
  a prefix that would get its first row and is not in `new_prefixes`. A prefix given for a unit with no
  uncoded job is ignored, and so is a `new_prefixes` entry that already has rows. Then it numbers every
  uncoded codable job in folder order, each prefix continuing from its maximum over **every** row
  (reserved rows included). Drafts are never coded. So a fully coded sibling's prefix cannot be taken by
  a new unit; a stage exported alone whose sub-groups are all coded `E4` continues `E4` in each; a new
  sub-group inside a coded stage continues the stage's prefix only when exported from a level where the
  stage is the unit.
- **`plan_units(units, stored)`** — per unit: codable / coded / uncoded counts, the prefixes held, and the
  proposal (the most used held prefix, ties → the lexicographically smallest; else `"E"` + the first ASCII
  digit run of the group name if it fits in 8 and the rule allows it; else none) with its reason, whether
  it is allowed and whether it is new. **`check_candidate`** checks a typed prefix by the same per-unit
  rule (`CodeIndex::may_take`, the one `plan_new_codes` applies); `si_check_prefix` calls it. A
  `PrefixHeldOutside` refusal names the holding job **and its code** (`job … (E3-001) outside this group
  already holds it`), the one text the export and the typed-prefix check both give.

**The assignment** (`assign_si_codes_conn`): one `BEGIN IMMEDIATE` — read the stored codes inside it,
re-validate with `plan_new_codes`, refuse a job that vanished since the caller read it, insert each code
with `source = 'export'`. A failure half-way rolls everything back. `export_group_si` calls it under the
`DbState` lock, before any file is written.

**The seed import** (`import_si_codes(csv_path, dry_run)`, `seed_conn`): reads a study's `INDEX.csv` —
≤ 16 MB, UTF-8, a leading BOM stripped, RFC 4180 (`csv.rs`), a header holding exactly one `code` and one
`job_id` column (other columns ignored), every field trimmed of ASCII whitespace — and imports it **all
or nothing** in one `BEGIN IMMEDIATE`. It refuses, naming the first 10 problems by line: a malformed
line (broken quoting, a wrong field count), a non-canonical code, a `job_id` that is not a canonical
lower-case hyphenated UUID, a job or a code twice in the file, a job that already has a different code,
a code held by another job (a reserved row's included), a draft job. A row identical to a stored one is
`unchanged` (decided by a read before the insert, never by a conflict clause). A `job_id` not in `jobs` is
**inserted anyway as a reserved row** (`source = 'seed'`) and listed in `reserved_missing_jobs` — never
skipped, so a deleted job's cited code survives. `prefixes_spanning_roots` names each of the file's
prefixes whose existing jobs, after the import, sit under more than one project root (ungrouped jobs are
under none). The seed does not apply the prefix rule: it records what was already cited. `dry_run`
checks and reports exactly what the real run would, and writes nothing. The research bundle's own
`INDEX.csv` (609 rows: `E1` 311, `E2` 37, `E4` 261) passes the dry run on an empty database
(`seed_dry_run_on_the_bundle_index`, ignored, run by hand).

**A restored DB backup** older than the last SI export loses the codes assigned since; re-seed from the
latest exported `INDEX.csv` before the next export.

## The SI export — the fourth projection (`export_group_si`, ADR-021 B12 amendment)

"For SI…" exports a group subtree for a paper's supporting information: stable codes, a nested tree with
readable names, `INDEX.csv`, the optimised geometries, `JOB_INFO.txt` per job, `README.txt` and a
`ManifestV2`. Always the **curated** allowlist. Three commands (`commands/si_export_run.rs`), with the
seed import `import_si_codes` above:

- **`si_export_plan(group_id) -> SiPlan`** — read-only, advisory: per top-level unit A1's `UnitPlan`
  (codable / coded / uncoded, held prefixes, the proposal, allowed, new) and the subtree's stale jobs
  (`list_stale_jobs_conn`) with their code and `StaleReason`, in folder order.
- **`si_check_prefix(group_id, unit_id, typed) -> PrefixCheck`** — read-only, advisory: the typed prefix
  upper-cased (`prefix`, null when not 1–8 of `[A-Z0-9]`), whether the per-unit rule lets that unit take it
  (`allowed`, through `check_candidate`), whether it is `new`, and when not allowed the export's own refusal
  text (`refusal`) and the holder (`holder`: its job id, its code read from `si_codes`, its group path from
  its project root read from `jobs` / `groups`). A malformed prefix is an answer (not allowed, the export's
  `MalformedPrefix` text); an unknown group or unit is an error, as in the export. On the same database
  state it gives the export's answer; the state can change before the export (a seed, a job moved or
  deleted), and the export then refuses before any write.
- **`export_group_si(group_id, dest_parent, prefixes, new_prefixes, allow_stale) -> ExportReport`** — the
  export; returns the export directory, the counts (jobs, coded, geometries, live, dirless, drafts), the
  codes assigned now, and the stale codes listed in the README.

**Off the IPC thread, one SI run at a time.** `export_group_si` and `import_si_codes` are `async` and run on
`spawn_blocking` (the `reparse_stale_jobs` pattern). Each first claims the one flag they share,
`SI_RUN_RUNNING` (`claim_si_run`: a `BulkRunGuard` with its own static and its own message, released on drop
and on a panic); a second SI export or code import while one runs is refused with `AppError::Conflict("an SI
export or a code import is already running; wait for it to finish")`, not queued. A bulk re-parse is **not**
excluded: one that rewrites a `results` row during the copy fails the export's database-side check loudly,
and the user re-runs it. After an app exit mid-run a partial `…-si-export` directory may remain and must be
deleted by hand; codes already assigned stay.

**Terms** (ADR Terms): draft = `status = 'draft'`; live = `queued` / `running` / `cancelling`; terminal =
`completed` / `parsed` / `failed` / `cancelled` / `lost`; codable = not draft; dirless = a codable job with
`job_dir` NULL. **Folder order** (`si_export/layout.rs`, `folder_tree`): tree pre-order from the root; inside
a group its own jobs (by `created_at`, then id), then its sub-groups (by name in Unicode code-point order —
Rust's `String` order —, then `created_at`, then id). It orders `INDEX.csv`, the `-N` suffixes and the
numbering of new codes. The walk is cycle-safe (a group is visited once).

**Three phases, one consistent database state (N-MED-3):**
1. Under the `DbState` lock (`prepare_si_export_conn`): read the tree, the jobs (with `input_content` and
   `completed_at`) and their whole `results` rows; refuse stale jobs unless `allow_stale` (naming them);
   refuse a job the files could not describe honestly (`plan::check_jobs`: an id unsafe in a file name, an
   unknown status, a stored row that is not readable, a qualifying geometry whose element and coordinate
   counts differ) — **before** the assignment, so a refused export assigns no code; assign the new codes in
   `assign_si_codes_conn`'s one transaction (A1's refusals, before any write); read the codes back; derive
   every job's facts (`si_export/plan.rs`, `job_facts`, which repeats the same checks).
2. **Without** the lock (`write_si_export`): the copy reads only the canonical job dirs and writes only under
   the new root.
3. Under the lock again (`verify_si_db_side_conn`): re-read the codes, the jobs' existence and their
   `results` rows (`parsed_at` included, so a re-parse is seen) and compare with the snapshot — a difference
   fails the export loudly ("… changed while the export was written; run it again"). The lock is then
   **released** and `verify_si_files` reads every written file back (below): the files are compared with the
   snapshot, not the database, so this does not weaken the check, and IPC calls do not queue behind it.

Both path guards run first, before anything is read: the jobs-root guard and `reject_if_under_app_root`
(`ExportGuards`, injectable so the tests use scratch roots). A failure after the assignment leaves the new
codes assigned — harmless, they are stable by design.

**The tree** (item 3): root `{slug(root)}-si-export` (`fresh_export_dir_named`, the same never-clobber
rule); inside, `README.txt`, `INDEX.csv`, `manifest.json`, `SI_geometries/`, and one directory per group,
nested as the tree, named `slug(name)` cut to 60 bytes (`cut_slug`: at the last `-` within the first 61
bytes, else hard at 60); siblings that collide take the smallest `N ≥ 2` such that `slug-N` is neither a
sibling's slug nor a name already given (`sibling_dir_names`: `a, a, a-2` → `a, a-3, a-2`). A job's
directory: `{code}_{slug(title)}_{first 8 of id}`, the slug cut the same way, in its group's directory (the
root's own jobs in the root). A live, dirless or draft job gets **no directory**. A slug is `[a-z0-9-]`, so it
never equals a job directory, `SI_geometries` or a root file. A job id that is not `[A-Za-z0-9-]` is refused
(it is embedded in file names).

**What is read from a job** (`si_export/classify.rs`; every keyword test whole-token and case-insensitive,
with the tokenizer the NEB and GOAT predicates share, `results::bang_lines_have_token`, and the block finder
of the SOLVATOR predicate, `results::has_percent_block`). **A `#` comment is cut first**: `kind`, `method`,
IRC / MD and `constrained` read each line up to its first `#` (`without_comments`), so `! Opt # OptTS` is
`min` and `method` carries no comment. The shared parser-side tokenizer `results::bang_lines_have_token` —
and so `input_has_neb` / `input_is_goat`, which route parsing — does **not** strip comments; a known
difference, left as it is (the belt-and-braces NEB / GOAT exclusions here read it unchanged).
- `method` — every `!` line, `#` comment cut, `!` stripped, trimmed, joined by one space;
- `constrained` — a `Constraints` token inside a `%geom` block (the region runs from `%geom` to the next `%`
  block opener or a line starting with `!` or `*`; `#` comments ignored);
- **qualifies for `SI_geometries/`** — status `parsed`, the stored `converged == true`, a non-empty
  `final_geometry`, not IRC (`! IRC` / `%irc`), not MD (`! MD` / `%md`), and — belt and braces — no scan spec
  (`parse_scan_spec`), not NEB, not GOAT. The parser gives no verdict to a scan, a NEB, GOAT or SOLVATOR, so
  the stored verdict carries the selection and a `! COpt` or `NormalOpt` job qualifies;
- `kind` — for a qualifying job `ts` when a `!` line has `OptTS`, else `min` (`OptTSx` is not `OptTS`); empty
  otherwise. The search requested, not a verified character.
The stored `data_json` is read through a narrow view (`StoredView`: `converged`, `final_geometry`,
`thermochemistry.temperature_k`), so a row from an older parser reads its missing fields as absent; a row
that is not JSON fails the export naming the job.

**`INDEX.csv`** (item 5, `si_export/text.rs`): UTF-8 with a BOM, RFC 4180 (a field with `,` `"` CR or LF
quoted, `"` doubled), every record ended by CRLF. Columns: `code, job_id, title, group, status, method, E_Eh,
G_Eh, H_Eh, ZPE_Eh, T_K, n_imag, converged, constrained, kind, created_utc, completed_utc, path, files` — one
row per codable job in folder order. `title`, `group`, `method` starting with `= + - @ '` get one leading `'`
(`formula_guard`); numbers never. Numbers in Rust's shortest round-trip `{}`; NULL → empty, never `0`.
`group` = the group names from the exported root down, joined by ` / `; `E_Eh` / `G_Eh` / `H_Eh` / `ZPE_Eh` =
`final_energy_eh` / `free_energy_g_eh` / `enthalpy_h_eh` / `zpe_eh`; `T_K` from `data_json`;
`created_utc` / `completed_utc` = `jobs.created_at` / `completed_at`; `path` = the job directory relative to
the root (empty without one); `files` = the ORCA artifacts copied (not `JOB_INFO.txt`).

**`SI_geometries/`** (item 6): one `{code}_{slug(title)}_{job id}.xyz` (the whole id) per qualifying job;
line 2 `{code} job:{uuid} (Å) kind={kind} constrained={true|false} E_Eh={…|NA} G_Eh={…|NA} n_imag={…|NA}`;
then `{element} {x:.8} {y:.8} {z:.8}` — the stored `final_geometry` in Å, unconverted (rule #11 at the parser
boundary).

**`JOB_INFO.txt`** (item 8): in each job directory, one `key: value` line per INDEX column, the same values
unguarded; a line break inside a value is written `\n` (a backslash `\\`), so it stays one line and
reverses. **`README.txt`**: the layout, the columns and units, what `E_Eh` is per job type, the code rule
and the re-seed note, the `G_Eh` sentence and the `kind` caveat verbatim; with `allow_stale`, the stale jobs
**without** an xyz, by code and reason, as "not assessed for SI_geometries" (a stale job that qualified is
not listed).

**`ManifestV2`** (item 9, `si_export/manifest.rs`): every `ManifestV1` field (with the thermochemistry
results), `exported_dir` nullable (a `/`-path; null for a draft, live or dirless job), `code` (null for a
draft), `kind`, `constrained`, `results.temperature_k` / `converged`, `files.failed` / `skipped_live` /
`no_job_dir`; `copy_mode` always `curated`; the two notes of the ADR verbatim (`SI_NOTES`). Built after the
copy, from its outcome.

**Post-conditions** (item 10, `si_export/verify.rs`), each read back from disk and failing loudly:
`manifest.json` parses as `ManifestV2` with version 2 and the two notes, every job once in folder order, its
code / kind / `constrained` / directory as the facts say, `files.no_job_dir` and the `results` values (present
iff a `results` row exists; the energies, `imaginary_count`, `temperature_k`, `converged`) as the
**snapshot's own rows** say — the JSON numbers within one unit in the last place, since `serde_json`'s float
parsing is not trusted to be correctly rounded —, the directories unique, each copied file present at the
copied byte count; the group directories unique per parent and present; `INDEX.csv` starts with the BOM, every
record ends in CRLF (`csv::records_end_in_crlf` — the reader alone accepts a bare LF), it parses, the header is
exact, one row per codable job in folder order, codes unique, `path` empty iff the job has no directory else
an existing directory named `{code}_…`, and **every column round-trips** (the five numbers bit-identical, the
free text with the guard applied to the source); the same for every `JOB_INFO.txt` (unguarded) and every xyz
line 2. **Each value is read by the column name the file itself carries** (`check_row`, the names spelled in
`verify.rs`, not taken from `INDEX_COLUMNS`), so a label written over the wrong column (`G_Eh` over the
enthalpy) fails at run time; a test pins `INDEX_COLUMNS` to the ADR's list as a literal. Each xyz's atom
count, element order and coordinates within 1e-8 Å of the stored geometry, read again from the snapshot;
`SI_geometries/` holds exactly the qualifying jobs' files, **qualification decided again by `qualifies` on the
snapshot's rows**, not taken from the facts the files were written from. They catch a **writer-side** error; a
unit missed at the parser boundary sits on both sides and stays the readers' post-condition.

**What the tests show** (`si_export/tests.rs`, `si_export_run/tests.rs`): a bundle-shaped tree (a root, three
stage groups, nested and colliding Ukrainian sub-groups, opt / OptTS / constrained / COpt / scan / NEB / SP /
IRC / MD jobs, a live, a dirless, a draft and two stale jobs, a prior numbering seeded through `seed_conn`
with a reserved row) exports with the expected codes per job id, the exact xyz list and no directory for the
live, dirless and draft jobs; each tampering of a written file (LF line ends, a rounded energy, a
Bohr-scaled coordinate, an extra xyz, a removed job dir, a truncated artifact, a changed JOB_INFO value) fails
the post-condition; a job deleted or re-parsed between the copy and the check fails the export;
`si_check_prefix` answers as the export does (the N-MED-1 case, MED-1 (a), a reserved row, a malformed input,
an unknown unit), and a seed between the check and the export makes the export refuse before any write; the
lock is free during the copy and the read-back; a second SI run is refused. The negative controls are listed
in `wiki/log.md` (2026-12-14, B12 Part A2 and Part B).

## The "For SI…" dialog (`src/export/SiExportDialog.tsx`)

A third button, **For SI…**, beside Curated… / Full… in the sidebar's per-group export chooser
(`GroupSidebar.tsx`) opens a modal dialog for that group. Its logic is pure in `src/export/si-dialog.ts`; the
typed wrappers (`siExportPlan`, `siCheckPrefix`, `exportGroupSi`, `importSiCodes`, `pickExportFolder`,
`pickIndexCsv`) are in `src/export/save.ts`; the TS types in `src/types.ts` mirror the Rust structs.

- It loads `si_export_plan` and lists every top-level unit with its counts and held prefixes. **Only a unit
  with `uncoded > 0` gets a prefix field** (a prefix for a fully coded unit is ignored by the export), pre-
  filled with the proposal and its reason, upper-cased as typed (ASCII only, as the backend), and checked by
  `si_check_prefix` 300 ms after the last keystroke (an answer for older text is dropped). It shows
  "allowed" (and "a new numbering"), or the export's refusal text with the holder's code and group path.
- Per prefix the backend marks `new`, a **tick** with the ADR's text ("E1 has no codes yet — numbering starts
  at E1-001. If this study was numbered before (a bundle, an older export), import its INDEX.csv first");
  only the ticked new prefixes are sent as `new_prefixes`.
- **The equal-prefix warning** (fork P3 option a): two or more units given one prefix that not every one of
  them holds (`UnitPlan.held`) — shown as a warning, **never** a reason to disable Export; the export's
  `PrefixShared` refusal decides and is shown verbatim.
- **Export…** is enabled only when no run and no re-parse started here is running, every field has text
  whose current check says allowed, every needed new numbering is ticked, and — with stale jobs — "Export
  anyway" is ticked; the reasons it is not are listed under it. It opens the folder picker and calls
  `export_group_si`; the result (the path, the counts, the new codes' range) or the backend's refusal
  **verbatim** is shown, and the plan is reloaded either way.
- Not a project root → the hint "Export the project root to number a whole study".
- Stale jobs: **Re-parse first** runs the existing bulk re-parse (`reparse_stale_jobs`, every stale job of
  the database; `reparse:progress` shown) with Export disabled while it runs, then reloads the plan; or
  **Export anyway** (`allow_stale`).
- **Import codes from INDEX.csv…**: the file picker, then `import_si_codes(dry_run = true)` and its report
  (inserted, unchanged, the reserved rows' job ids, the prefixes spanning projects); when reserved rows would
  be written, the **Import** button stays disabled until "these rows are permanent" is ticked; then the real
  run, and the plan is reloaded.
- **The run outlives the dialog** (`src/export/si-run.ts`, a Zustand store): an export, an import or the
  dialog's re-parse is this window's one SI run; closing the dialog does not cancel it, reopening shows it as
  running with Export and Import disabled, and when it ends with no dialog open its outcome goes to a native
  message. After a webview reload the store is empty while a backend run may still hold its flag; the next
  start is then refused by the backend's message, shown verbatim (no command asks for the flag — none is
  needed). A second start while one runs in this window is refused the same way: `runSi` records the
  refusal as `last` (shown like a backend refusal) and the run already going is left alone.

Render and layout are Anton's live gate in WebKitGTK.

