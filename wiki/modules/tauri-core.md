# Module: Rust core (src-tauri/)

**Status:** Phase 2.5 complete. LocalBackend runs ORCA end-to-end (spawn, pinning, sequential
queue, cancel with MPI-rank sweep); molecule library; streaming convergence parse (`parser.md`)
and output search (`output_search.rs`); `jobs.scene_json` snapshot (schema v4); and xTB
pre-optimization (`xtb.rs` — off-thread starter, killpg + cwd sweep, post-conditions). Built on
the job model + Phase 0 scaffold.

## Responsibilities & boundaries

Job state machine, SQLite ownership, ExecutionBackend implementations, sidecar lifecycle, log
tailing, settings, and **all external-process spawning** (ORCA and xtb — ADR-009; the sidecar
never runs a binary). The runtime mechanics of running ORCA live in
`wiki/modules/execution-backends.md`; result parsing in `wiki/modules/parser.md`.

## Files

- `lib.rs` — Tauri builder, setup hook, exit handling, invoke-handler registration.
- `db.rs` — SQLite open + versioned migrations (v1–v30).
- `run_times.rs` (+ `run_times/backfill.rs`) — a job's real run times (ADR-024 o28): the pure core
  `decide`, the one writer of the pair `record_run_times_conn`, `run_s_conn`, and the one-shot backfill
  pass. See "Run times" below.
- `results.rs` — store/read parsed results (all four artifact readers) into the `results` table
  (ADR-012); the completion hook lives in `local_backend`. See `modules/artifact-readers.md`.
- `orca_json.rs` — spawn `orca_2json` (ADR-009), lazy-cached gbw→JSON in the job dir (unit 3.7).
- `error.rs` — `AppError` (thiserror).
- `sidecar.rs` — `SidecarManager`: spawn/health-poll/kill uvicorn; the version handshake.
- `commands/{settings,jobs,molecules,reactions,groups,server_profiles,remote_jobs,memory,manual,export,si_codes_store,si_export_run,mcp}.rs`
  — Tauri command surface (thin wrappers over `*_conn`). Beside them, pure cores the commands call, with no
  command of their own: `commands/export_group.rs` (the export manifests and naming), `commands/si_codes.rs`
  (the SI-code rules), `commands/si_export.rs` + `commands/si_export/` (the SI export's layout,
  classification, text, `ManifestV2` and post-conditions), and `commands/transliterate.rs` (`slugify`'s
  transliteration table, ADR-021 B12 amendment item 4). See [group-export](group-export.md).
- `csv.rs` — a small RFC 4180 reader (`parse_records`, `strip_bom`, `records_end_in_crlf`): the seed
  import reads a study's `INDEX.csv` with it, and the SI export's round-trip post-condition parses its own
  `INDEX.csv` back with the same reader and, on top, requires every record to end in CRLF (the reader
  alone also accepts a bare LF).
- `mcp/` — the MCP orchestration server's core (ADR-027): the classifier, input assembly, grant core,
  steps A/C, reconciliation, source resolver, memory preflight and `SidecarSmiles` (the sidecar's
  SMILES call), the read tools' cores (`mcp/tools/`), and the transport (`mcp/server/`: the lock, the
  socket, the server with twenty-three tools — `get_grant`, the fifteen read tools and `wait_for_jobs`
  (the seventeen reads of `TOOL_KINDS`) and the six write tools — the lifecycle, the relay; `wiring.rs`
  connects it to setup, `ExitRequested` and `main.rs`). Its commands are the grant
  commands and the switch's `mcp_status`/`mcp_set_enabled` in `commands/mcp.rs`. See
  `modules/mcp-server.md`.
- `lineage.rs` — geometry lineage (ADR-031): `LineageRef` (MCP's `SourceRef` or the lineage-only
  `job:<id>/mode:<k>:<±δ>`), its canonical `Display` and `parse_canonical` (a text is accepted only if it
  formats back to itself; shared fixture `tests/fixtures/lineage/lineage_refs.json`); `SourceStamp`
  (`Recorded { source_ref, source_job_id }` / `Unrecorded { note }` (≤ 500 bytes) / `None`), whose
  `recorded` asserts the canonical round-trip and derives `source_job_id` from the ref; and
  `stamp_for(conn, claimed, input)`, which resolves the claimed ref on the caller's connection (MCP's
  `resolve_db_conn`; a `mode:` ref is recomputed in Rust from `.hess` column `k` via `mode_column`) and
  compares it with the input's strict `* xyz` block through `assemble::check_same_atoms` (1e-6 Å). A match
  is Recorded; anything else is Unrecorded with the reason; only a failed round-trip is an `Err`. A NaN
  on either side is a mismatch (lineage's finite pre-check names it; `check_same_atoms` refuses it too).
  `stamp_for_with_step` is the same body, also naming the step that refused (`RefusedAt::Resolve` /
  `Compare`) for the backfill's counts.
  - **The writers' claims (L3).** `SourceFrame` is the tagged serde enum `create_optts_job` requires
    (`{"kind":"final"}`, `{"kind":"scan","k"}`, `{"kind":"neb_image","k"}`, `{"kind":"neb_ts"}`,
    `{"kind":"mode","k","delta_ang"}`; unknown fields refused — `Final {}` and `NebTs {}` are empty struct
    variants because serde's `deny_unknown_fields` does not bite on a unit variant of an internally tagged
    enum); `SourceFrame::claim(source_job_id)` builds the claimed `LineageRef`, so no caller passes a
    free-text ref. `reopt_claim(ensemble_id, index: i64)` is the re-opt claim `job:<e>/goat:<index>`, `Err`
    for a negative index (shared by `create_reopt_job` and the backfill). `mcp_source_stamp(reference)` is
    MCP step A's stamp: Recorded with the canonical form of the parsed source, never an error (see
    `modules/mcp-server.md`, "The geometry source").
  - **The write boundary: `SourceStamp::columns`.** `Recorded`'s fields are public (the ADR's shape), so
    every write of the three columns goes through `columns()`, which refuses (as `AppError::Internal`) a
    Recorded whose ref does not pass `parse_canonical` or whose `source_job_id` is neither `f(ref)` nor
    `None`, and an Unrecorded note that is empty or over 500 bytes. The id written is **recomputed** as
    `f(ref)` and written through `(SELECT id FROM jobs WHERE id = ?)`, so a source that does not exist at
    the write leaves the ref with a NULL id (the deleted-source state of §6), never a 787.
  - **`lineage/chain.rs`** — the job card's two **read** commands (ADR-031 §8, L4; no write, no filesystem),
    registered in `lib.rs`. `get_source_chain(job_id) -> SourceChain { elements: Vec<ChainElement {id, title,
    status, source_ref, source_note}>, end: ChainEnd }`, **newest last** (the last element is the job asked
    about; each element's `source_ref` is the frame of the *previous* one it was seeded from). The walk
    follows `source_job_id` at most `MAX_HOPS` = 32 times (so ≤ 33 elements) and keeps a visited set — a
    cycle is data the CHECKs and the FK do not forbid (`source_job_id = id` satisfies both). `end`
    (`{"kind": ...}`, snake_case) says what the walk stopped on, in stored terms: `root` (the oldest names no
    source — a None or an Unrecorded job, whose `source_note` is on its element), `ref {source_ref}` (the
    oldest still has a ref and no job: a deleted source, `molecule:`, `smiles:` — also a `source_job_id`
    whose row is gone with the FK off; the ref is returned as stored, never resolved), `cycle {job_id}`,
    `capped`. `NotFound` for an unknown id. `list_derived_jobs(job_id) -> Vec<DerivedJob {id, title, status,
    source_ref}>` is `WHERE source_job_id = ?1 ORDER BY created_at, id` on `idx_jobs_source_job` (a test
    plans it); the frame label is built in TypeScript (`jobs/lineage-ref.ts`). `NotFound` for an unknown id.
  - **`lineage/backfill.rs`** — the startup pass of ADR-031 §7. `backfill_on_startup(conn) ->
    Option<BackfillReport>` is what `lib.rs` calls (see "Startup sequence"): with the `lineage_backfill`
    settings key set it runs nothing (`None`); otherwise it runs `backfill_sources_conn` once and sets the
    key (value `completed`) **only when the report says `completed`**, so an incomplete run runs again at the
    next start. It never fails: a marker that cannot be read is logged and the pass runs anyway (it is
    idempotent); a marker that cannot be written is logged; **a panic in the pass is contained** — the
    whole pass runs under `catch_unwind`, a panic is logged, the marker stays unset, an open transaction is
    rolled back and the gate returns `None`, so setup goes on (pinned by
    `a_panic_in_the_pass_is_contained_and_leaves_the_db_usable` through the `backfill_on_startup_with` seam). Pinned by `the_marker_gates_a_second_start`
    (rows made after the first start stay None on the second) and `an_incomplete_run_leaves_the_marker_unset`;
    `real_db_copy_startup_gate_runs_once` (ignored; `ORCASTUDIO_DB_COPY_DIR`) runs `init_db` and the gate
    twice on a copy of a real database.
    `backfill_sources_conn(conn) -> BackfillReport` never fails: re-opt children (the v15 pair, unstamped)
    go through `stamp_for_with_step` with the claim `reopt_claim` builds (`job:<ensemble>/goat:<index>`) against the child's own
    input — Recorded is written, anything else stays None (counts `recorded`, `unreadable` (did not
    resolve, or a negative index), `non_match`, `errors`); MCP jobs get the `source` of their lowest-id
    `create_job` audit row with a `proposed`/`submitted` disposition and JSON-object args holding a string
    `source` (step A's row: step C's duplicate and the reconciliation's `{"outcome_of":"reconciliation"}`
    are passed over), parsed by `SourceRef::parse` and written Recorded (counts `recorded`,
    `source_deleted` (of those, the source job is gone: ref kept, id NULL), `not_json`, `no_source`,
    `unparsable` (a value the audit's `clip` cut ends in `…`), `errors`). An `Err` for one job is logged
    with its id and counted, and the pass goes on; `completed` is false only when a part cannot list its
    rows. One stderr line carries the counts. Every write goes through
    `write_backfilled_stamp_conn(conn, job_id, &SourceStamp)`: Recorded only, only where all three columns
    are NULL (so a second run changes nothing), never a job as its own source. On a migrated copy of the
    real database (706 jobs) the pass records 17 re-opt children and 587 MCP jobs, nothing else counted,
    and a second start runs nothing (about 3 s for `init_db` plus the pass in a debug build).
  - **Every write of the three columns is one of three statements** (pinned by
    `every_write_of_the_stamp_columns_is_one_of_the_known_writers`, a scan of the production sources'
    SQL literals): `create_job_with_source_conn`'s INSERT and `write_backfilled_stamp_conn`'s UPDATE, both
    taking their columns from `columns()`, and `delete_job_conn`'s nulling of `source_job_id` (§6). So no
    stamp is written by a later UPDATE. The scan matches an INSERT, UPDATE or REPLACE literal naming a
    column; it does not see SQL assembled at run time (`format!`, `concat!`, pieces in several literals).
  - **Shared fixtures with the TypeScript** (`tests/fixtures/lineage/`): `source_frames.json` (the
    `sourceFrame` JSON shapes, read by `the_shared_source_frame_shapes_read_and_write_back` and
    `src/jobs/lineage.test.ts`); `saddle_ts.json` (the saddle TS as Rust stores it, written and checked by
    `the_saddle_fixture_is_the_saddle_rust_reads`) and `connectivity_children.json` (the Connectivity
    children the TypeScript builds from it, written and checked by `src/scene/connectivity.fixture.test.ts`;
    `the_typescript_connectivity_children_are_recorded` creates each and requires `job:ts/mode:6:±δ`).
    `LINEAGE_FIXTURES_WRITE=1` rewrites the file of the side it is set for.
- `main.rs` — `orcastudio --mcp` runs the MCP stdio relay and exits, before `run()` (no window, no
  GTK); anything else runs the app.
- `models/{job,molecule}.rs` — row structs (`COLUMNS` + `from_row`).
- `local_backend.rs` — ORCA execution, queue, cancel (see `execution-backends.md`).
- `cpu_presets.rs` — measured core-pinning presets (see `execution-backends.md`).
- `result_extraction.rs`, `convergence.rs` — result/convergence parsing (see `parser.md`).
- `output_search.rs` — streaming output search + presets.
- `xtb.rs` — xTB pre-optimization.
- `secrets.rs` — Anthropic API key in the OS keyring (ADR-015): `KeySource` four-state resolution
  + store/read/delete; the key never leaves Rust. See below.
- `anthropic.rs` — the **single** outbound network path to Anthropic (ADR-015): the minimal
  `verify` call; model + API version in constants; no logging of key or body.

## Database & migrations (`db.rs`)

`init_db(data_dir)` opens `orcastudio.db` under `dirs::data_dir()/orcastudio`. `migrate()` is
version-aware and **forward-only to `SCHEMA_VERSION`**: it ensures the v1 base, reads the stored
`schema_version`, and steps forward, so a v1 DB upgrades straight through to the current version in
place. All steps are idempotent (`IF NOT EXISTS` / `INSERT OR IGNORE`) — a user-changed `orca_path`
survives a restart.

- **v1** — `settings` k/v table; seeds `orca_path=/opt/orca/orca` and (idempotently, no bump)
  `cpu_preset=interactive`, `cpu_mask=8-15`, `cpu_nprocs=8`, `xtb_path=xtb`.
- **v2** — `jobs` table: `id` (UUID v4 TEXT PK), `title`, `input_content` (full `.inp`), `status`
  (default `draft`), `job_dir`, `energy` (REAL), `wall_time` (REAL), `error_message`, `created_at`
  (`datetime('now')`), `started_at`, `completed_at`. `Option` columns stay `NULL` until their
  lifecycle step fills them. Every `datetime('now')` is **UTC on the laptop's clock** (measured for
  the bundled SQLite 3.46.0 under `TZ=Europe/Kyiv`: `db::tests::sqlite_datetime_now_is_utc_under_a_non_utc_tz`,
  ADR-024 o22.14.6), so the view converts it (`formatLaptopUtc`).
- **v3** — `molecules` table: `id` (UUID v4 TEXT PK), `name`, `formula` (default `''`), `xyz` (full
  standard xyz), `charge`/`multiplicity` (INTEGER, defaults 0/1), `tags` (comma-separated TEXT,
  default `''`), `created_at`. **Not** linked to `jobs` — no `molecule_id` FK yet (Phase 4.5).
- **v4** — additive `ALTER TABLE jobs ADD COLUMN scene_json TEXT` (nullable); old jobs carry `NULL`.
- **v5** — `results` table: parsed `.property.txt` per job (Phase 3, ADR-012 + ADR-004). Shape:
  a few **narrow typed columns** (`final_energy_eh`, `dipole_magnitude_au`, the thermochemistry
  fields, `parser_version`, `parsed_at`) for the card and future job-list sorting, plus one
  **`data_json` TEXT** column holding the full parsed structure. `job_id` is the PK (FK →
  `jobs(id)` ON DELETE CASCADE); one row per job, **upserted idempotently** (`ON CONFLICT(job_id)
  DO UPDATE`) so re-parsing updates, never duplicates. `create_results_table` is factored out so
  tests build just this table. Units are in the column names (rule #11); `t_times_s_eh` is **T·S
  in Eh, not entropy S** (measured `entropyS == H − G`).
- **v6** — `results.imaginary_count INTEGER` (nullable), the negative-frequency count from
  `.hess` (unit 3.6): the job list sorts by it and the minimum/TS warning stands on it. Added by a
  **guarded** `ALTER` (`column_exists` via `PRAGMA table_info`) so the additive step is idempotent
  across paths — `create_results_table` already carries the column for a fresh install, and the
  guard covers a DB that stopped at v5.
- **v7** — `results.homo_lumo_gap_eh REAL` (nullable), the HOMO/LUMO gap from `orca_2json` (unit
  3.7); same guarded-`ALTER` pattern. NULL without an ORCA `.gbw` (xTB/GOAT).
  - **What `data_json` gains (units 3.6–3.7):** vibrational data (frequencies/IR/normal-mode
    matrix with the `$atoms` element order), the `_trj.xyz` **trajectory** (frames = opt cycles,
    element order stored once + per-frame Å coords + comment energy), and MO **energies +
    occupancies**. **`MOCoefficients` are never stored** — the n×n block is ~52–62% of the
    orca_2json JSON and useless to us (rule #5); the reader streams past it. Trajectory-size note:
    the longest measured run is 26 frames × 8 atoms; a realistic 30-cycle × 50-atom opt is ~tens of
    KB of JSON — kept inline; if a pathological run ever bloated the row, the switch is frames→file
    path (not done, not needed).
- **v8** — a one-time **data backfill**, not a schema change (`SCHEMA_VERSION = 8`; no column added):
  `UPDATE jobs SET energy = (SELECT r.final_energy_eh FROM results r WHERE r.job_id = jobs.id)` for
  every job whose `energy` is still NULL but whose parsed `results` row already holds the value (unit
  3.9 defect 2 — the `output.out` tail regex missed a final energy measured **164 KB past the 64 KB
  window** on a 33-atom Freq, while the authoritative tier had it). Idempotent: it touches only NULL
  energies and only where a non-NULL `final_energy_eh` exists, so an already-filled job is never
  clobbered and a never-parsed job stays NULL. **Guarded** on `jobs.energy` existing so migration-test
  fixtures that stub `jobs` as `(id)` only skip cleanly. See `debugging/007`.
- **v9** — the **ORCA manual index** (Phase 4.3, ADR-013), the first tables the manual owns:
  `manual_sections` (row per section; synthetic `id` PK, **nullable `anchor`** + `anchor_source`,
  `body_md`, JSON `breadcrumb`/`labels`, index on `(orca_version, file)`), **`manual_fts`** — an
  **external-content** FTS5 over `manual_sections` so the body is not duplicated — and
  `manual_provenance`. Created via `create_manual_tables` (factored out, like `create_results_table`).
  Ingest + search live in `src/manual/index.rs`. Full schema: `modules/manual-index.md`.
- **v10** — additive `ALTER TABLE jobs ADD COLUMN index_map_json TEXT` (nullable, guarded `ALTER` like
  v6/v7). Holds the job's `IndexMap<OrcaIndex>` as one of two shapes (`results::StoredIndexMap`,
  externally tagged), **written once at `create_job`** (unit 1e):
  - `{"minted":[<AtomId u32s in text-row order>]}` — minted from the **submitted `input_content`**
    verified against the scene (`orcastudio_core::mint_index_map`: element sequence + float-tolerant
    coords, the `xyzMatchesScene` standard). Never from the scene alone — a scene/text drift SKIPS.
  - `{"skipped":"<reason>"}` — a **self-describing skip**: text↔scene mismatch, or an input form we
    cannot map (`* xyzfile`, `%coords`, no inline block). The job is not blocked.
  `results::resolve_job_mapping` reads it at parse: a minted map is used (cross-checked against the
  artifact via a **scene-sourced** anchor, so a corrupted stored map is caught — see
  `modules/artifact-readers.md`); a skip / NULL / legacy row falls back to the derived identity map
  (unit 1d). A clone / "new iteration" mints its OWN map (it runs through `create_job`).
- **v11** — additive `ALTER TABLE jobs ADD COLUMN scene_log_json TEXT` (nullable, guarded `ALTER` like
  v6/v7/v10; ADR-017 unit 2b). Holds the serialized **operation log** (log format v1, scenes v2
  inside), **co-written with `scene_json` in the same INSERT** at `create_job` — so the two are atomic
  and a later restore can cross-check them. The frontend's `restoreSceneLog` honours the log only if
  its current snapshot equals `scene_json`; on a mismatch the **log is rejected (named reason) and the
  snapshot wins** — `scene_json` (the map-minting contract above) stays more authoritative than the
  history. NULL for pre-v11 / no-scene jobs (a legacy job seeds a fresh log on New iteration). The
  `Job` struct + `Job::COLUMNS` carry `scene_log_json` as the 13th column so `get_job`/`list_jobs`
  return it to the UI.
- **v12** — additive `ALTER TABLE molecules ADD COLUMN is_reagent INTEGER NOT NULL DEFAULT 0`
  (guarded `ALTER` like v10/v11 — on the **table** existing, via `column_exists("molecules","id")`, so
  the migration fixtures that stub a DB without `molecules` skip cleanly; Phase 4.2 tail-2). A **role
  flag** so the `molecules` table doubles as the **user reagent catalog**: a user-saved reagent is a
  molecules row with `is_reagent = 1` plus its (mandatory) `charge` — the `charge` column already
  existed, so no new geometry storage. Existing rows and every `create_molecule` save default to 0, so
  the molecule library and its screen are unchanged. Two new commands split the one table by role:
  `create_reagent(name, xyz, charge)` (charge is a plain `i32`, **never** an `Option`/default — the
  ADR-014 no-silent-charge rule) and `list_reagents` (`WHERE is_reagent = 1`); `list_molecules` now
  filters `WHERE is_reagent = 0`. `Molecule::COLUMNS`/`from_row` carry `is_reagent` (bool from the 0/1
  INTEGER) as the 9th column. Frontend converter + curated↔user split: `src/scene/reagent-catalog.ts`.
- **v13** — the **reaction/pathway data model** (Phase 4.5 Stage C1, ADR-007 as amended). Two new
  grouping tables + a nullable `jobs.pathway_id`:
  - `reactions(id TEXT PK, name TEXT NOT NULL, description TEXT, created_at)` — a named transformation
    (ADR-007's central object).
  - `pathways(id TEXT PK, reaction_id TEXT NOT NULL REFERENCES reactions(id), label TEXT NOT NULL,
    created_at)` — one approach geometry under a reaction. **Lean by design:** it does NOT store the
    scan coordinate/method/profile (those live in the attached job's input/results; C2 reads them
    there — one source of truth).
  - `ALTER TABLE jobs ADD COLUMN pathway_id TEXT REFERENCES pathways(id)` — nullable, guarded `ALTER`
    like v10/v11 (on `jobs` existing). ADD-COLUMN-with-REFERENCES is legal because the default is NULL.

  **Normalized deviation from ADR-007's sketch:** a job carries `pathway_id` **only** — no
  `reaction_id` on jobs; the reaction is derived by joining `pathways`. Two columns that can disagree
  is the trap this project refuses; one source of truth wins over the one-join saving. **Jobs-survive
  invariant (load-bearing):** jobs are the work, reactions/pathways are grouping metadata —
  `delete_reaction` nulls the `pathway_id` of every job attached to its pathways and deletes the
  pathway rows; `delete_pathway` nulls its jobs' `pathway_id` and deletes the row; **neither ever
  deletes a job.** A promoted-then-ungrouped scan job is exactly the standalone job it was.
  `pathway_id = NULL` is the normal state for every job today; the model is purely additive. In C1
  the `Job` struct did not carry the column; **C2a adds `pathway_id` as `Job`'s 14th column**
  (`Job::COLUMNS`/`from_row`, `Option<String>`) so the reaction UI can map a pathway to its attached
  job by matching `Job.pathway_id == Pathway.id` (the job carries the FK; the pathway does not — one
  source of truth). **Referential integrity lives in the commands** (for clean `NotFound` errors and
  correct delete ordering): `create_pathway` under a missing reaction and `attach_job_to_pathway` with a
  missing job/pathway return `NotFound` with no orphan/partial write. **Correction (measured 2026-08-08,
  rule #10):** the older claim here — "this DB leaves SQLite FK enforcement off, the `REFERENCES`
  clauses are docs" — is **false**. The `bundled` SQLite is compiled with
  `SQLITE_DEFAULT_FOREIGN_KEYS=1` (`PRAGMA foreign_keys` reads **1**, and
  `pragma_compile_options` lists `DEFAULT_FOREIGN_KEYS`), so `REFERENCES` clauses are **actively
  enforced** on every connection. The command-level checks are therefore belt-and-suspenders (nicer
  errors), and **delete ordering is load-bearing** — a parent row must be deleted after its children or
  SQLite raises error 787 (`SQLITE_CONSTRAINT_FOREIGNKEY`); the commands already order it child-first.
  This corrects the same "FK off" phrasing wherever it recurs in the codebase comments. Commands (`commands/reactions.rs`, thin wrappers over `*_conn`, `Reaction`/`Pathway`
  in `models/reaction.rs`): `create_reaction(name, description?)`, `list_reactions`,
  `rename_reaction(id, name)`, `delete_reaction(id)`, `create_pathway(reaction_id, label)`,
  `list_pathways(reaction_id)`, `delete_pathway(id)`, `attach_job_to_pathway(job_id, pathway_id)` (the
  bottom-up **promote**, permissive about job kind — comparability guards are C2),
  `detach_job_from_pathway(job_id)`. Four cargo controls: `migrate_v12_to_v13_adds_reaction_tables_and_preserves_data`
  (db.rs) + `delete_reaction_keeps_jobs`/`referential_integrity_is_enforced`/
  `standalone_job_unaffected_by_reaction_model` (commands::reactions); the delete-keeps-jobs control is
  **bite-verified** (a naive DELETE-instead-of-NULL cascade turns it red). Frontend types:
  `Reaction`/`Pathway` in `src/types.ts` (no component yet — that is C2).
- **v14** — the **summed reactant reference** for absolute barriers (Phase 4.5 Stage C2b-2a, ADR-018).
  One lean join table:
  - `reaction_reference_jobs(reaction_id TEXT NOT NULL REFERENCES reactions(id), job_id TEXT NOT NULL
    REFERENCES jobs(id), created_at, PRIMARY KEY (reaction_id, job_id))` — a reaction's reactant
    reference is a **list of references to optimized-reactant jobs whose parsed final energies SUM** to
    `E(ref)`, and it is **optional** (0+). One job = pre-reaction complex; 2+ = separated reactants
    (e.g. substrate + BH₄⁻). Additive + idempotent (`CREATE IF NOT EXISTS`); the `(reaction_id, job_id)`
    PK makes `add_reference_job` idempotent.

  **Honest-or-absent (load-bearing, ADR-018):** `E(ref) = Σ` of the reference jobs' `final_energy_eh`,
  read on demand from the authoritative `results` tier (ADR-012) — **never cached** on `reactions` (no
  two-sources-of-truth drift). `reaction_reference_energy(reaction_id) -> { jobs, energy_eh }` returns
  `energy_eh = Some(Σ)` **only if the list is non-empty AND every job is parsed**; if ANY reference job
  is unparsed/running/failed the reference is **incomplete → `energy_eh: None`**, with `jobs` still
  listing all of them (the missing one's `final_energy_eh` is `None`) so the C2b-2b UI can name it. A
  partial sum is never returned — a wrong `E(ref)` would silently poison every absolute barrier.
  Expressed totally via `Option<f64>: Sum<Option<f64>>` (None if any element is None), no `unwrap`.
  **Jobs-survive (same as v13):** `delete_reaction` also `DELETE FROM reaction_reference_jobs WHERE
  reaction_id = ?` (before the parent row); `remove_reference_job(reaction_id, job_id)` drops the
  grouping row only. Neither ever deletes the job — it stays standalone in the Jobs list.
  Commands (`commands/reactions.rs`, `ReferenceJob`/`ReferenceEnergy` in `models/reaction.rs`):
  `add_reference_job(reaction_id, job_id)` (errors `NotFound` if either is absent; idempotent),
  `remove_reference_job(reaction_id, job_id)`, `list_reference_jobs(reaction_id) -> Vec<ReferenceJob {
  job_id, title, final_energy_eh: Option<f64> }>`, `reaction_reference_energy(reaction_id)`. Four cargo
  controls: `migrate_v13_to_v14_adds_reference_jobs_and_preserves_data` (db.rs) +
  `reference_energy_incomplete_is_none_not_partial`/`reference_energy_sums_when_all_parsed`/
  `delete_reaction_keeps_reference_jobs`/`add_reference_job_integrity_and_idempotent`
  (commands::reactions). The incomplete-not-summed and delete-keeps-jobs controls are **bite-verified**
  (a partial `filter_map` sum, and a naive job cascade, each turn them red). Frontend types mirror the
  structs — `ReferenceJob`/`ReferenceEnergy` in `src/types.ts` — but no component yet (absolute
  barriers in the overlay are C2b-2b).
  **Integrity point (now built — Phase 4.7.1):** `delete_job` exists and DOES `DELETE FROM
  reaction_reference_jobs WHERE job_id = ?` (plus NULLing re-opt children; `results` cascades) before
  removing the job — see the "Deleting a job" section below. No deleted job leaves a dangling
  reference row.
- **v15** — DFT re-opt fan-out linkage (Phase 4.5 Stage D unit D2a). Two nullable FKs on `jobs`
  tagging a re-opt child back to its source: `source_ensemble_job_id` (the GOAT ensemble job) +
  `source_conformer_index`. **No new table** — the conformer set of a fan-out is DERIVED by `GROUP BY
  source_ensemble_job_id`, not stored. Guarded ALTER; migration test
  `migrate_v14_to_v15_adds_source_fks_and_preserves_jobs`.
- **v16** — **job groups** (Phase 4.7.2, ADR-019). A `groups` table (adjacency list) + a nullable
  `jobs.group_id`. `groups(id, name, parent_id TEXT REFERENCES groups(id), created_at)` —
  `parent_id` is **NOT** `ON DELETE CASCADE` (a cascade would destroy a subtree; delete-with-promotion
  is done in the command). `ALTER TABLE jobs ADD COLUMN group_id TEXT REFERENCES groups(id) ON DELETE
  SET NULL` (one group per job — a tree, not tags). Groups are **pure metadata, never a filesystem
  hierarchy** — moving a job is `UPDATE jobs.group_id`, zero fs ops (the `job_dir` never moves).
  Guarded ALTER; migration test `migrate_v15_to_v16_adds_groups_table_and_group_id_and_preserves_jobs`.
  Full data-layer contract (cycle guard on move, promotion-to-parent on delete): `modules/groups.md`.
- **v17** — **NEB two-file jobs** (Phase 4.5 Stage E3a-1). `ALTER TABLE jobs ADD COLUMN
  aux_files_json TEXT` — a nullable JSON `{filename: content}` map for jobs that need a SECOND file in
  their isolated dir (a NEB-TS job's `product.xyz` end image). Written at create time (`create_neb_job`),
  **materialized into the job dir at RUN time** by `prepare_job_dir` (so the "one dir, created at run"
  invariant, rule #3, is unchanged — no pre-created draft dirs), with a basename guard refusing any name
  that could escape the dir. Generic (any job type could carry aux files); NULL for every normal job.
  Guarded ALTER.
- **v18–v23** — server profiles and the remote job columns (Phase 5, ADR-023/ADR-024): `server_profiles`
  and `jobs.backend_id` (v18), `slot_count`/`availability_window` (v19), the remote job coordinates
  (v20), the pending cancel (v21), the pending submit (v22), the server host facts (v23). Each is
  documented on `SCHEMA_VERSION` in `db.rs` and in `modules/server-profiles.md`, `modules/remote-jobs.md`
  and `modules/execution-backends.md`.
- **v24** — **the MCP orchestration server** (ADR-027 decision 5, unit M1b). Additive only:
  - `jobs.origin TEXT NOT NULL DEFAULT 'user' CHECK (origin IN ('user','mcp'))`, `jobs.mcp_reasons`
    (JSON), `jobs.grant_id` (FK to `mcp_grants`, `CHECK (grant_id IS NULL OR origin = 'mcp')`) and
    `jobs.mcp_state` (`CHECK (mcp_state IS NULL OR (mcp_state = 'submitting' AND grant_id IS NOT
    NULL))`). Every existing job reads `origin = 'user'`, the rest NULL. `Job` carries all four
    (`JobOrigin`), after `submit_pending_since`;
  - `mcp_grants` (targets and levels as JSON; `max_jobs`, `max_in_flight` ≥ 1; a stored
    `charged_jobs` with `CHECK (charged_jobs >= 0 AND charged_jobs <= max_jobs)`) with the
    **expression** partial unique index `mcp_grants_one_unrevoked ON mcp_grants((revoked_at IS NULL))
    WHERE revoked_at IS NULL` — the column form would enforce nothing (NULLs are distinct in a UNIQUE
    index; re-measured by `the_column_form_index_would_enforce_nothing`);
  - `mcp_audit` (bounded `args`, the three dispositions or NULL; no FK, so the audit outlives a job):
    one row per disposition or outcome, not per tool call (ADR-027 M3 amendment, item 3; the encoding
    is in `modules/mcp-server.md`, "The audit log").

  Tests: `fresh_db_migrates_to_v24_with_the_mcp_tables`,
  `migrate_v23_to_v24_keeps_every_row_and_defaults_origin_to_user` (every v23 table compared value by
  value, plus a job and a profile with every column seeded non-NULL and read back literally; the
  fixture is built by `migrate_to(conn, 23)`, so the v24 arm has never run on it), `the_v24_arm_reruns_over_its_own_columns`, `the_v24_checks_reject_every_forbidden_state`,
  `the_expression_index_refuses_a_second_unrevoked_grant`, and the ignored real-copy test
  `real_v23_db_copy_migrates_to_v24_without_touching_any_row` (`ORCASTUDIO_V23_DB_COPY`). The
  grant, step and reconciliation cores over these tables live in `mcp/`.
- **v25** — **the target an MCP job was assembled for** (ADR-027 M4c amendment, item 2). One column,
  `jobs.mcp_target TEXT CHECK (mcp_target IS NULL OR (origin = 'mcp' AND mcp_target <> ''))`: `local`
  or a server profile id, the target the stored input's `%maxcore` was fitted for: written by
  `create_job`'s step A inside its transaction, copied by an automatic retry, and rewritten only by
  Anton's retarget (`retarget_mcp_draft`, ADR-027 M4d amendment), which re-fits `%maxcore` in the same
  transaction; `submit_job` refuses a Claude draft on any other target, and each draft→queued
  transition re-checks a mismatch (`mcp::steps::refuse_target_mismatch_conn`). Nullable (every existing row,
  MCP drafts included, stays NULL: no backfill, such a draft is not runnable); no FK (a deleted profile
  leaves the value and the run refuses; an `ON DELETE CASCADE` would also trip the job-delete pin).
  Guarded ALTER on `origin` and on the column; the arm is gated on `target >= 25`, so
  `migrate_to(conn, 24)` still builds a v24 fixture. `Job` carries it as `mcp_target`, after
  `mcp_state`. Tests: `fresh_db_migrates_to_v25_with_mcp_target`,
  `migrate_v24_to_v25_keeps_every_row_and_leaves_mcp_target_null` (every table, the MCP tables
  included, compared value by value, with the job `full` holding every v24 column non-NULL; the fixture
  is built by `migrate_to(conn, 24)`), `the_v25_arm_reruns_over_its_own_column`,
  `the_v25_check_rejects_a_user_row_and_an_empty_target`, and the ignored real-copy test
  `real_v24_db_copy_migrates_to_v25_without_touching_any_row` (`ORCASTUDIO_V24_DB_COPY`).
- **v26** — **molecules in the group tree** (ADR-030 §5, unit U3). One column,
  `molecules.group_id TEXT REFERENCES groups(id) ON DELETE SET NULL` — the v16 `jobs.group_id` form; every
  existing molecule takes NULL (no project). `delete_group_conn` promotes molecules explicitly (SET NULL is
  the fallback only). Guarded ALTER on `molecules.id` and on the column; the arm is gated on `target >= 26`,
  so `migrate_to(conn, 25)` builds a v25 fixture. `Molecule` carries it as `group_id`, after `is_reagent`
  (`COLUMNS`/`from_row` index 9). Tests: `fresh_db_migrates_to_v26_with_molecule_group_id`,
  `migrate_v25_to_v26_keeps_every_row_and_leaves_group_id_null` (every table compared value by value; the
  molecule `m-full` holds every v25 column non-NULL, beside a reagent; the fixture is built by
  `migrate_to(conn, 25)`), `the_v26_arm_reruns_over_its_own_column`,
  `the_v26_fk_refuses_a_missing_group_and_falls_back_to_null`, and the ignored real-copy test
  `real_v25_db_copy_migrates_to_v26_without_touching_any_row` (`ORCASTUDIO_V25_DB_COPY`).
- **v27** — **geometry lineage** (ADR-031 §1, unit L2). Three nullable `jobs` columns in order and one
  index: `source_ref TEXT`; `source_job_id TEXT REFERENCES jobs(id) CHECK (source_job_id IS NULL OR
  source_ref IS NOT NULL)`; `source_note TEXT CHECK (source_note IS NULL OR (source_ref IS NULL AND
  length(CAST(source_note AS BLOB)) <= 500))`; `idx_jobs_source_job ON jobs(source_job_id)`. The CHECKs are
  the v20 form, so the three states of `SourceStamp` hold in the database too. The FK has **no**
  `ON DELETE` action (the v15 pattern): `delete_job_conn` nulls `source_job_id`, and a path that forgets
  fails with 787. Schema only — no ref is written by SQL; the re-opt and MCP backfill is the checked pass
  in `lineage/backfill.rs` (F5). Guarded ALTERs on `jobs.id` and per column; the arm is gated on
  `target >= 27`, so `migrate_to(conn, 26)` builds a v26 fixture. `Job` carries the three fields after
  `mcp_target` (`COLUMNS`/`from_row` indices 27–29; the TS `Job` mirrors them). Tests:
  `fresh_db_migrates_to_v27_with_the_lineage_columns` (the FK's `on_delete` is `NO ACTION`),
  `migrate_v26_to_v27_keeps_every_row_and_backfills_nothing` (every table compared value by value; the
  job `full` carries a v15 re-opt pair, so a SQL backfill would show), `the_v27_arm_reruns_over_its_own_columns`,
  `the_v27_checks_reject_every_violating_row` (an id without a ref, a ref beside a note, a 502-byte note of
  251 characters, an id naming no job → 787; each by UPDATE and the first two by INSERT), and the ignored
  real-copy test `real_v26_db_copy_migrates_to_v27_without_touching_any_row` (`ORCASTUDIO_V26_DB_COPY`;
  on the 2026-12-11 copy: 13 tables, 706 jobs, 1308 audit rows unchanged, integrity ok, 0 FK violations).
- **v28** — **real run times** (ADR-024 o28, unit A10). Three nullable `jobs` columns in order:
  `run_started_at TEXT`, `run_ended_at TEXT`, `run_clock TEXT CHECK ((run_clock IS NULL AND
  run_started_at IS NULL AND run_ended_at IS NULL) OR (run_clock IS NOT NULL AND run_clock IN
  ('laptop','server') AND run_started_at IS NOT NULL AND (run_ended_at IS NULL OR run_ended_at >=
  run_started_at)))` — the v20 form, the CHECK on the last column naming the other two. A pair is
  all-NULL, a start alone, or a start and a later end; never an end without a start, never a time
  without its clock. `run_clock IS NOT NULL` is explicit: SQLite passes a CHECK that evaluates to NULL
  and `NULL IN (…)` is NULL, so o28 item 1's original text (corrected in the ADR) admits a clockless start without it (measured in
  `run_times::tests::the_v28_check_refuses_every_illegal_pair`). The arm **fills nothing**; the pair is
  written only by `run_times::record_run_times_conn`. Guarded ALTERs on `jobs.id` and per column; gated
  on `target >= 28`. `Job` carries the three fields after `source_note` (`COLUMNS`/`from_row` indices
  30–32; the TS `Job` mirrors them, `run_clock: "laptop" | "server" | null`). Tests: `fresh_db_migrates_to_v28_with_the_run_time_columns`,
  `migrate_v27_to_v28_keeps_every_row_and_fills_nothing` (every table value by value, on a v27 fixture
  built by `migrate_to(conn, 27)` whose terminal job has times and a job dir),
  `the_v28_arm_reruns_over_its_own_columns`, and the ignored real-copy test
  `real_v27_db_copy_migrates_to_v28_without_touching_any_row` (`ORCASTUDIO_V27_DB_COPY_FOR_V28`).
- **v29** — **one automatic retry of a job lost to a server restart** (ADR-024 o29, unit A8). Two
  `jobs` columns in order: `retry_of_job_id TEXT` — **no FK** (the `mcp_audit.job_id` precedent: the
  link outlives a deleted original; readers serve null for an id that is gone) — and `auto_retry
  INTEGER NOT NULL DEFAULT 0 CHECK (auto_retry IN (0,1))`, 1 only on a row the poller created as a
  retry (the "never a retry of a retry" rule reads it, so deleting an original never makes its retry
  eligible); the index `jobs_one_retry`, `UNIQUE … ON jobs(retry_of_job_id) WHERE retry_of_job_id IS
  NOT NULL` (a job is retried at most once, whatever the code above it does); and
  `server_profiles.auto_retry_lost INTEGER NOT NULL DEFAULT 1 CHECK (auto_retry_lost IN (0,1))`, the
  per-profile switch — **not** a target field, so changing it keeps the verification stamp. The arm
  **fills nothing** (existing rows read the defaults: NULL, 0, 1); the two `jobs` columns are written
  only by `poller::retry::create_retry_conn`, the switch only by the profile commands. Guarded ALTERs on
  each table and per column, `CREATE UNIQUE INDEX IF NOT EXISTS`; gated on `target >= 29`. `Job` carries
  `retry_of_job_id: Option<String>` and `auto_retry: bool` after `run_clock` (`COLUMNS`/`from_row`
  indices 33–34); `ServerProfile` carries `auto_retry_lost: bool` (index 16), `ProfileFields` an
  `auto_retry_lost: Option<bool>` (`None`: the column default on create, kept on update), and the
  `create_server_profile`/`update_server_profile` commands an optional `auto_retry_lost` argument.
  Tests: `fresh_db_migrates_to_v29_with_the_retry_columns`, `migrate_v28_to_v29_keeps_every_row_and_fills_nothing`
  (every table value by value, on a v28 fixture built by `migrate_to(conn, 28)` holding a `lost` job
  and a run-time pair), `the_v29_arm_reruns_over_its_own_columns`,
  `a_job_is_retried_at_most_once_by_the_index`, and the ignored real-copy test
  `real_v28_db_copy_migrates_to_v29_without_touching_any_row` (`ORCASTUDIO_V28_DB_COPY_FOR_V29`).
- **v30** — **stable SI codes** (ADR-021 B12 amendment, item 2). One table,
  `si_codes(job_id TEXT NOT NULL PRIMARY KEY, prefix TEXT NOT NULL CHECK (length(prefix) BETWEEN 1 AND 8
  AND prefix NOT GLOB '*[^A-Z0-9]*'), number INTEGER NOT NULL CHECK (typeof(number) = 'integer' AND
  number >= 1 AND number <= 999999999), assigned_at TEXT NOT NULL, source TEXT NOT NULL CHECK (source IN
  ('export','seed')), UNIQUE (prefix, number))` — the code a job is cited by, `"{prefix}-{number:03}"`.
  **No FK**: a deleted job keeps its row (a *reserved* row), so its code is never issued again.
  **Insert-only by the database**, three triggers: `si_codes_no_update` (`BEFORE UPDATE`) and
  `si_codes_no_delete` (`BEFORE DELETE`) abort with `'si_codes is insert-only'`; `si_codes_no_conflict`
  (`BEFORE INSERT … WHEN EXISTS (… job_id = NEW.job_id OR (prefix = NEW.prefix AND number = NEW.number))`)
  aborts with `'si_codes conflict: job or code already assigned'`. The third is what closes the
  conflict-clause forms: measured on the bundled SQLite, with it dropped `INSERT OR REPLACE` silently
  replaces the row holding a code (the delete trigger does not fire for a REPLACE resolution) and
  `INSERT OR IGNORE` returns 0 rows with no error (`si_codes_conflict_trigger_is_what_stops_replace`);
  with it, every form — `INSERT OR REPLACE`, `REPLACE INTO`, `INSERT OR IGNORE`, `INSERT OR ABORT`, a
  plain insert, an `ON CONFLICT DO NOTHING` upsert — aborts and the table is unchanged. The schema text
  is the one constant `SI_CODES_V30_DDL`, all `IF NOT EXISTS`, so a re-run is a no-op; the arm **fills
  nothing** and touches no existing row; gated on `target >= 30`. Written only by
  `commands::si_codes_store` (the seed import `import_si_codes`; the SI export's assignment
  `assign_si_codes_conn`, called by `export_group_si`), always through its one plain `INSERT INTO si_codes`. **Source pin**, belt and braces to the
  triggers: `si_codes_pin_tests` asserts every literal SQL text in the non-test sources naming the table
  or a trigger is a plain `INSERT INTO si_codes`, a `SELECT`, or the v30 schema verbatim (once, in
  `db.rs`) — no `REPLACE`, `IGNORE`, `CONFLICT`, `UPDATE`, `DELETE`, `DROP`, `ALTER`. It reuses
  `job_delete_pin_tests`' lexer (`sql_texts`, `normalized`, the test-module detection) and has the same
  limits: literal SQL only, not SQL built at run time, not `src-tauri/tests/` or test modules. Tests:
  `fresh_db_migrates_to_v30_with_the_si_codes_table`,
  `migrate_v29_to_v30_keeps_every_row_and_creates_only_si_codes` (every table value by value on a v29
  fixture built by `migrate_to(conn, 29)`; the added schema objects are exactly the table, its two
  autoindexes and the three triggers; a second run and a re-run of the arm change nothing),
  `si_codes_refuses_update_and_delete`, `si_codes_refuses_every_conflict_clause_form`,
  `si_codes_conflict_trigger_is_what_stops_replace`, `si_codes_checks_refuse_every_bad_value`, and the
  ignored real-copy test `real_v29_db_copy_migrates_to_v30_without_touching_any_row`
  (`ORCASTUDIO_V29_DB_COPY_FOR_V30`). **A restored DB backup** older than the last SI export lacks the
  codes assigned since: re-seed from the latest exported `INDEX.csv` before the next export.
- The queue statuses (`queued`, `cancelled`) and `parsed` needed **no migration** — `status` is TEXT.
- Migration tests assert preservation across each step (…`migrate_v6_to_v7_adds_homo_lumo_gap`,
  `migrate_v7_to_v8_backfills_energy_from_results`, `migrate_v8_to_v9_adds_manual_tables_and_preserves_data`,
  `migrate_v9_to_v10_adds_index_map_json_and_preserves_jobs`,
  `migrate_v10_to_v11_adds_scene_log_json_and_preserves_jobs`,
  `migrate_v12_to_v13_adds_reaction_tables_and_preserves_data`,
  `migrate_v13_to_v14_adds_reference_jobs_and_preserves_data`; version assertions use `SCHEMA_VERSION`,
  not a literal). The reagent role + persistence are covered in `commands::molecules`
  (`reagent_role_separates_from_the_molecule_library`, `reagent_persists_across_reopen`). A separate `fts5_is_available_with_ranking_and_snippet`
  test gates the bundled SQLite's FTS5 support (Phase 4 / ADR-013 stands on it) — not a migration.
  Verified against a copy of the real DB: 13 existing jobs preserved across 3→4.

**Per-atom data rule (the load-bearing storage invariant).** Per-atom arrays go into `data_json`
**with the element sequence they were verified against** — charges next to their own
`elements`/`atomic_numbers`, the gradient next to the `order_elements` of its `$Geometry`. There is
**no** position-keyed "result atom" table: a DB row outlives the code that knew the order, so a bare
positional array would strand the atoms it belongs to (exactly ADR-010's concern, at the longest
horizon). A storage-boundary post-condition (rule #9) reads the row back after writing and asserts
the per-atom counts and element order survived serialization. Details: `results.rs`,
`modules/artifact-readers.md`.

**`scene_json` semantics** (ADR-008 #5 + amendment): a versioned `SceneFragment` snapshot written
**once at create time** — the job's input is immutable, so its snapshot is too (no update path). It
**annotates** `input_content`; the text stays authoritative for geometry (the frontend's
`restoreScene` reconciles them). **`scene_log_json`** (v11, ADR-017 unit 2b) rides alongside it —
the operation log, co-written in the same INSERT and cross-checked against `scene_json` on New
iteration (a diverged log is rejected, the snapshot wins).

## Models (`models/`)

`Job` and `Molecule` mirror their tables 1:1 (`#[derive(Serialize)]`); `Reaction`/`Pathway`
(`models/reaction.rs`, v13) and `Group` (`models/group.rs`, v16 — `{ id, name, parent_id:
Option<String>, created_at }`) follow the same shape. `from_row` hydrates from a
row in `COLUMNS` order; `COLUMNS` is the single source of truth for the select list (`Job` gained
`scene_json` as its 11th column in v4). `JobStatus` = `Draft | Queued | Running | Cancelling |
Completed | Parsed | Failed | Cancelled | Lost`, serialized to/from lowercase strings on the wire and
in the DB (`as_str`/`from_db`; the TS `JobStatus` union tracks it in lockstep). State machine:
`draft → queued → running → completed → parsed`, with `failed` and `cancelled` from `queued` or
`running`; remote jobs add `cancelling` (live, not terminal: a cancel reached the server and some
processes still run — `running`/`queued` → `cancelling` → `cancelled` or another verdict, ADR-024
o22.5) and the terminal `lost` (the wrapper is gone with no `.exit_code`, o25.1). `is_terminal()` is
`completed | parsed | failed | cancelled | lost`. **`parsed` is post-`completed`**
(Phase 3): the calculation already succeeded; `parsed` only adds that our `.property.txt` parse of
it succeeded too. The two failure modes are kept distinct — a `failed` job is a calculation that
failed; a `completed` job with an `error_message` is a calculation that ran fine but whose results
would not parse (OUR problem, not the run's); and a completed job with no `.property.txt` is
"nothing to parse", not a failure. There are no upload or sync states: a remote job's transfers
happen inside `queued` (submit) and before its terminal write (the fetch). An unknown status string
from the DB → `AppError::Internal` via `from_db`.

**The job's times.** `created_at`, `started_at` and `completed_at` are the app's own events on the
laptop's clock (`datetime('now')`, UTC): created, first seen running (a local spawn; a remote job's
first poll that saw it running), finalised. `run_started_at` / `run_ended_at` / `run_clock` (v28) are
the job's **real run**, both ends on the host `run_clock` names; they are never compared with the other
three (Decision j). See "Run times" below.

## Run times (`run_times.rs`, ADR-024 o28)

- **Sources** (read from the laptop's job dir only, never over ssh): a local job — start = its
  `started_at` (spawn), end = `.exit_code`'s mtime (laptop-written), clock `laptop`; a remote job —
  start = `.started`'s `started_at` (`remote::markers::parse_started`), end = `.exit_code`'s mtime in
  the laptop copy (the server's, kept by `rsync -a`), clock `server`.
- **The pure core `decide(&RunEvidence) -> Decision`** (o28 items 2–3): ends floored to whole seconds;
  an end kept only if `end ≥ start`, only if `|(end − start) − TOTAL RUN TIME| ≤ 3 s` when ORCA's total
  is known (the stored `wall_time`, else `extract_wall_time` over `read_tail(output.out,
  RESULT_TAIL_BYTES)`), and for a local job only if `end ≤ completed_at + 1 s`; a rejected end is
  withheld (NULL) with the start kept. No pair for a local job with no `started_at`, a remote job with
  no `.started`, a `.started` that does not parse (read capped at 4 KiB), or a start the formatter
  cannot render.
- **The one writer `record_run_times_conn(conn, job_id)`** — the only SQL that writes the three
  columns (`run_times::tests::the_pair_writer_is_the_only_sql_that_writes_the_three_columns`). It acts
  only on a terminal row (`JobStatus::is_terminal`: no live write), formats epochs with SQLite's
  `datetime(?, 'unixepoch')` (the one formatter), writes under a savepoint and reads the row back
  (rule #9: the epochs and the clock asked for, else rolled back). It **never fails its caller**: a
  read, write or post-condition failure, or a panic (the body runs under `catch_unwind`), leaves the
  pair unchanged and logs a `run times: job <id>: …` line (`eprintln!`; the crate has no logging
  facade). It never takes `DbState::lock()`. `record_run_times_checked` returns the `RecordOutcome`
  (the backfill counts it).
- **Called from inside the three terminal SQL writers**, after their UPDATE: `finalize_job_conn`, the
  terminal arm of `update_job_status_conn` (`completed`/`failed`/`cancelled`/`lost`), and
  `ssh_backend::mark_cancelled_conn` (when a row was written). Every terminal path goes through one of
  them (the poller's `finalise` and `finalise_evidence`, `finalise_lost`, the local backend's finish,
  cancel and spawn-failure paths, `reconcile_on_startup`). A coverage test,
  `every_statement_that_sets_completed_at_is_followed_by_the_pair_writer`, scans the production
  sources: exactly three SQL literals write `completed_at`, and each is followed by the call in its
  function (the function bounded by its own closing brace at its own indentation, so a sibling method's
  call cannot cover a miss). A second scan, `every_terminal_status_write_is_one_of_the_three_writers`,
  requires every SQL literal whose SET gives `status` a terminal value or a `?N` to sit in one of the
  three writers, and every INSERT naming `status` to be the job insert (`'draft'`) or a `#[cfg(test)]`
  fixture — so a terminal write that skips `completed_at` is caught too. Inside a caller's transaction
  the writer rolls back only its own savepoint: the caller's writes and `COMMIT` stand.
- **`run_s_conn`**: a stored pair's duration through SQLite's `strftime('%s', …)`, `None` unless both
  ends are set, and `None` above `RUN_S_SHOWN_MAX` (9,999,999 s) — the MCP tools' `run_s`.
- **The backfill** (`run_times/backfill.rs`, built like `lineage/backfill.rs`):
  `backfill_run_times_conn` lists `completed`/`parsed`/`failed`/`cancelled`/`lost` jobs with
  `run_clock` NULL and writes each through `record_run_times_checked` (the stored `wall_time` is the
  cross-check) in one transaction, each row under its own `catch_unwind`; it returns counts (`both`,
  `start_only`, `end_withheld`, `no_pair`, `failed`). `run_times_backfill_on_startup` runs it behind the
  `run_times_backfill` settings key (set only after a completed run, also with zero rows), the whole
  pass under `catch_unwind` with a ROLLBACK of an open transaction. `lib.rs` setup calls it after
  `reconcile_on_startup` and the lineage pass, before `app.manage` (see "Startup sequence"). Residual: an older build ignores the columns, so jobs it finalises keep no
  pair after a re-upgrade (the marker is already set).

**Completion → parse hook** (`local_backend::parse_results_after_completion`, shared by the live
finish path and startup reconciliation): once a job is `completed`, read `input.property.txt`,
`verify` it against the reference geometry extracted from the job's own `input_content` (the reader
never reads `input.inp`), store + read back, and advance to `parsed`. A parse failure records the
reason and leaves the job `completed`; a missing artifact leaves it `completed` silently. The
`read_job_results` command returns the stored structure to the frontend's `ResultsCard`. The
`.hess` reader runs in the same hook when `input.hess` is present (its reference is the
`.property.txt` final geometry — the Freq geometry — via a distance-invariant check); absent for
SP/GOAT, which is normal.

**Forward note (Phase 5).** `ParseOutcome::NoArtifact` is currently silent and conflates two cases
that will diverge under remote execution: "this calculation type produces no such file" (fine) and
"rsync has not pulled it back yet" (a transient the UI should reflect). Not reworked now — flagged
so it is not lost when `SshBackend` lands.

## Errors (`error.rs`)

`AppError` variants: `Database`, `Sidecar`, `Io`, `Internal` (poisoned mutex etc.),
`NotFound(String)`, `Backend(String)` (spawn failure / bad config / queue issues). **Serialized to
the frontend as a plain string** today; the `{code, message}` structured surface is aspirational —
revisit when the UI needs error codes.

## Startup sequence (setup hook, `lib.rs`)

open + migrate SQLite → `local_backend::reconcile_on_startup(&conn)` (advance any job left
`running` by a crash — see `execution-backends.md`) → `lineage::backfill::backfill_on_startup(&conn)`
(ADR-031 §7: the one-time source pass behind the `lineage_backfill` marker; never fails, one stderr line
with the counts) → `run_times::backfill::run_times_backfill_on_startup(&conn)` (ADR-024 o28 item 5: the
one-time run-times pass behind the `run_times_backfill` marker, from the laptop's own marker copies; after
reconcile, whose terminal writes record their own pairs; never fails, a panic contained, one stderr line
with the counts; `run_times::backfill::tests::setup_runs_the_pass_after_reconcile_and_before_manage` pins
reconcile → pass → manage) → manage `DbState(Mutex<Connection>)` (the
`Connection` is `Send`, not `Sync`) → the MCP lifecycle (`mcp::server::wiring::app_lifecycle`, over the
managed `DbState` and the data dir, which `memory_estimate` reads with `/proc/meminfo`; managed as
`Arc<McpLifecycle>`) and its `mcp-tick` thread, whose first step runs at
once (a path refusal is a status reason, never a setup error; ADR-027, `modules/mcp-server.md`) →
`JobRunner` + `InFlight` (the per-job in-flight guard) +
`LiveLog` + `PollerMemory` + `RemoteStates` (the remote poller's state and the per-job remote records
the view reads, all empty on launch) + `XtbRunner` + `CrestRunner`
→ `prune_diagnostic_dirs` off-thread (xtb) → a thread that runs `try_start_next` to resume `queued`
jobs → spawn the sidecar + `Arc<SidecarManager>` + a background health-poll thread → last, the
`remote-poller` thread (`poller::app::start`), which resumes monitoring every non-terminal remote job
([execution-backends.md](execution-backends.md), "The loop").

**Exit.** `RunEvent::ExitRequested` only hands off: `mcp::server::wiring::exit_requested` asks the MCP
lifecycle, and `api.prevent_exit()` is called exactly when the decision is not `PassThrough`. The
exit flow then runs **off the main thread** on Tauri's blocking pool, in this order: **the local queue
stopped for good** (`JobRunner::pause_for_exit` sets a terminal exit flag, separate from the user's
pause, so neither the slot the killed job frees nor a Resume click during the wait starts a queued ORCA
job; ADR-027 M3 amendment, item 4) → the MCP stop and its
wait → `terminate_on_exit` (an ORCA tree's MPI ranks escape its process group) → the sidecar stop →
the MCP lock release → `exit_ready` → `app.exit(0)`, whose own `ExitRequested` passes through
(`exit_ready` is set first; a test pins it). It runs the same way when MCP was never switched on
(nothing to wait for). Each step is guarded against a panic, and a backstop thread ends the process
with `libc::_exit(1)` if the flow has not reached `app.exit` within 60 s, or if the process is still
alive 10 s after it (`modules/mcp-server.md`, "The wiring"). `Drop` on `SidecarManager` is a last
resort only on a normal exit: it runs on neither `_exit` nor `process::exit`, so on a backstop end the
backstop runs `stop_sidecar` itself (after the queue pause and the kill; its three steps are bounded at 20 s). `terminate_on_exit` waits up
to 2 s for a job still starting (pgid 0) and kills it too; its worst case is ≈14 s. The
poller is **not joined** on exit: its threads end with the process, and the ssh/rsync children of
in-flight steps (own process groups) are left to the OS (ADR-024 o18, decided by Anton).

## Commands (thin wrappers over `*_conn(&Connection)` helpers)

- **Settings:** `get_settings() -> HashMap<String,String>`, `set_setting(key, value)` (body
  `set_setting_conn`; it refuses the MCP switch's key `mcp_enabled` with `Invalid`, because the MCP
  lifecycle's `set_enabled` is that row's only writer — ADR-027 M2 amendment, item 2,
  [mcp-server.md](mcp-server.md)), `get_sidecar_status() -> SidecarStatus { status, port, version, expected_version }`.
- **Jobs:** `create_job(title, input_content, scene_json: Option<String>, scene_log_json: Option<String>) -> Job` (UUID, inserts
  `draft`, snapshot written once; its `create_job_conn` is a thin wrapper over
  `create_job_with_source_conn(…, stamp: &SourceStamp)`, which writes the ADR-031 source stamp in the
  **same INSERT** — `create_job_conn` passes `SourceStamp::None`; the derived-create commands below and
  MCP step A pass the stamp they decided); `list_jobs() -> Vec<Job>` (`created_at DESC`); `get_job(id)`
  (`NotFound`); `rename_job(id, title) -> Job` — rename a job's **display title** only (unit 3):
  **NotFound-first** (a gone id refuses before any validation), then the stored value is the
  **trimmed** title and an **empty/whitespace-only** result is **REFUSED** (`AppError::Backend`, not a
  silent coerce — "a job always has a non-empty title" is a data-model invariant enforced at the Rust
  boundary because a frontend guard is bypassable and an MCP rename must be held too; an empty title
  would break the row render and make export's `slugify` fall back to `"job"`). **State-agnostic**
  (unlike `delete_job` — a running job renames fine; no `job_dir`/queue/process touch, title ≠ the ORCA
  input) and **non-retroactive** (a derived child's baked-in `— <old title>` is a create-time snapshot,
  left as-is); `submit_job(app, id, target: Option<String>)` (async; no target → enqueues locally
  and returns `null` at once; a server profile id → the remote submit off the IPC thread, returning
  its `SubmitResponse`; a job Claude is submitting, `mcp_state` set, is refused with `Conflict` on both
  arms — ADR-027 decision 5; and, under the same lock as that read, a Claude draft (`origin = 'mcp'`)
  is refused with `Conflict` when its stored `mcp_target` is NULL ("assembled before targets were
  stored — delete it and ask Claude again"), when its stored profile no longer exists ("its target
  profile was deleted — delete it and ask Claude again"), or when `target` (`None` = this machine) is
  not its stored target ("this draft is set to run on <target>; run it there, change its target, or
  delete it") — ADR-027 M4c amendment, `mcp::steps::refuse_off_target_conn`; each arm's own transition
  (`local_backend::queue_draft_conn`, `ssh_backend::persist_submit`) re-checks only a mismatch on the
  row it reads, because Anton's retarget can land in between (M4d amendment, item 6,
  `refuse_target_mismatch_conn`); a user draft is unchanged; see
  `modules/mcp-server.md` "The `submit_job` guard"); `cancel_job(id) -> CancelResult` (async: `spawn_blocking` of the per-job
  body `cancel_one_job` — the app's poller → `commands::jobs::cancel_job_core`, shared with "Cancel
  Claude's jobs" — which claims the guard itself — a remote live job's
  cancel is recorded and delivered now or left pending, never refused for being busy; a local job is
  dispatched to its backend, `{"result":"dispatched"}`); `undo_cancel(id) -> UndoResult` (sync, no
  guard: one locked write, ADR-024 o22.3 — both in
  [execution-backends.md](execution-backends.md#remote-cancel-record-deliver-undo-adr-024-o223o224));
  `retry_remote_submit(id)` (refuses a job Claude is submitting, like `submit_job`) /
  `label_remote_job(id)` (async, remote jobs only — [execution-backends.md](execution-backends.md#sshbackend-ssh_backendrs) "Commands and the
  in-flight guard"); `retry_remote_fetch(id) -> StatusStep` (async; the manual fetch retry after
  3 failed fetches, guarded); `watch_job_log(id, open: bool)` (a job view's live log opened/closed;
  never calls ssh — the remote poller, `execution-backends.md` "The remote poller");
  `remote_job_state(id) -> RemoteStateRead { seq, state }` (sync, memory only: the job's remote
  record and the launch-wide change number, read together — `execution-backends.md` "The remote
  record"); `delete_job(app,
  id)` (see below; claims the in-flight guard and refuses a busy job). No command sets an arbitrary status: the
  generic setter is internal only (`update_job_status_conn`), since it could mark a live remote job
  anything;
  `pause_queue()` / `resume_queue()` /
  `is_queue_paused() -> bool`; `read_job_output(id, tail_lines: Option<usize>) -> Vec<String>`;
  `read_job_output_for_viewer(id) -> OutputContent`; `read_job_convergence(id)`;
  `read_job_ensemble(id) -> String`; `open_job_folder(id)`; `search_job_output(id, opts) ->
  SearchResult`; `get_search_presets()`.
- **Child-job create sides (source refuses on a missing source, rule #9):** each decides its **geometry
  source** (ADR-031 §4) with `lineage::stamp_for` on the connection it holds under `db.lock()` — the
  claimed ref resolved and compared with the child's own `* xyz` block within 1e-6 Å — and writes it in
  its one INSERT (`create_job_with_source_conn`); the returned `Job` carries `source_ref`/`source_job_id`
  (Recorded) or `source_note` (Unrecorded). A claim that does not resolve or does not match is
  Unrecorded with the reason and **the child is still created** (D4); only a missing source job refuses
  (`NotFound`), as before. The pathway, group and aux UPDATEs that follow are unchanged.
  `create_reopt_job(source_ensemble_job_id, source_conformer_index, title, input_content) -> Job` —
  a DFT re-opt child of a GOAT conformer, stamped with the two v15 linkage FKs (Stage D2a;
  `modules/conformer-reoptimization.md`); its claim is `job:<ensemble>/goat:<index>` (a negative index
  is Unrecorded, "conformer index `<i>` is not a 0-based index", and the v15 pair is still written).
  `create_optts_job(source_job_id, source_frame, title, input_content) -> Job` — a **source-agnostic**
  OptTS-refine child (Stage E1a, ADR-020): `source_job_id` is **any** job (a scan, a 2D surface, a NEB,
  a TS with Freq); `source_frame` (`SourceFrame`, invoke key `sourceFrame`, **required** — a call
  without it fails at `invoke`; the frontend calls it only through the typed `createOptTsJob`,
  `src/jobs/lineage.ts`) names the frame the seed came from, and Rust builds the claimed ref from
  the two; if the source is on a pathway the TS **joins it** via the shared
  `attach_job_to_pathway_conn` (made `pub(crate)` for this one reuse). Both create a `draft`; the
  caller `submit_job`s it. The (charge, mult) + no-Scan-leak post-conditions live in the pure TS
  builders (`buildReoptInput` / `buildOptTSInput`), which throw before the command is called.
  `create_neb_job(reactant_job_id, product_job_id, title, inp_content, product_xyz_content) -> Job` —
  a NEB-TS child (Stage E3a-1) that mirrors `create_optts_job` but carries a **second file**: the
  product end image travels in `aux_files_json` (`{"product.xyz": …}`, v17) and is materialized into
  the isolated dir at run (rule #3). Both endpoint jobs must exist (→ `NotFound`); the child joins the
  **reactant's** pathway, its NEB role from `! NEB-TS`; its source is the **reactant only** (D3):
  `job:<reactant>` against the input's one inline block (the user-editable buffer, so an edited buffer is
  Unrecorded). The same-order + charge
  post-conditions live in the pure `buildNebInput`, which throws before the command is called.
- **Molecules:** `create_molecule(name, formula, xyz, charge, multiplicity, tags, group_id?)` (an
  unknown group → `NotFound`, nothing inserted), `list_molecules()` (newest first), `get_molecule(id)`,
  `update_molecule(id, …)` (full update; does not touch `group_id`), `delete_molecule(id)` — each
  `NotFound` on a missing id. Contract: `modules/molecules.md`.
- **Groups (v16, Phase 4.7.2, ADR-019; `commands/groups.rs`, `Group` in `models/group.rs`):**
  `create_group(name, parent_id: Option<String>) -> Group` (parent must exist or `NotFound`),
  `list_groups() -> Vec<Group>` (all nodes; the UI builds the tree from `parent_id`),
  `rename_group(id, name) -> Group`, `move_group(id, new_parent_id: Option<String>)` (**cycle-guarded**
  reparent; `None` = to root), `move_job(job_id, group_id: Option<String>)` (`None` = ungroup;
  one-row `UPDATE`, **no fs op**), `move_molecules(ids, group_id: Option<String>)` (v26: all or nothing,
  refuses a reagent), `delete_group(id)` (**promotion**: child groups + jobs + molecules re-parented
  to the deleted group's parent, a post-condition, then the row removed), `group_direct_counts()` (what
  is filed directly in each group: jobs and library molecules). Pure metadata — **zero filesystem access** in
  the whole module. Contract + the two load-bearing rules: `modules/groups.md`.
- **CPU / xtb:** `get_cpu_presets() -> Vec<CpuPresetInfo>`; `xtb_version`, `xtb_optimize`,
  `xtb_cancel` (see below).
- **CREST (Stage F F1b, `crest.rs`):** `crest_grow(solute_xyz, solvent_xyz, opts) -> ()` and
  `crest_cancel()` — the **ephemeral QCG-grow runner**, a byte-for-byte mirror of `xtb_optimize` /
  `xtb_cancel` (off-thread starter, single-slot mutex, killpg cancel). Emits **`crest:done`**
  (`CrestGrowDone { result, growth }` — the F1a seed cluster + the display growth table) / **`crest:error`**
  (`{ message, dir? }`), beside `xtb:done` / `xtb:error`. Binary is the `crest_path` setting (default
  `/opt/crest/crest`, never bundled — #7). **K3: no jobs row, no persistence** — the persisted artifact is
  the later F2 ORCA re-opt. See `modules/crest-microsolvation.md`.
- **API key (ADR-015, `secrets.rs` + `anthropic.rs`):** `api_key_status() -> KeySource`,
  `set_api_key(key)`, `delete_api_key()`, `verify_api_key() -> String`. **No command returns the
  key** — the frontend learns only the source *state*. `KeySource` is a four-variant enum
  (`stored-in-keyring` / `absent` / `from-environment` / `unavailable`, internally-tagged kebab);
  the state carries only `last4` for recognition, never the key. The fallback trigger is a
  *distinct third state* (`NoDefaultStore` = "no keyring backend", ≠ `NoEntry` = "keyring empty");
  the env var (`ANTHROPIC_API_KEY`) is read **only** when the keyring is unusable, and that source
  is shown in the UI — **no silent plaintext write to the DB**. `set_api_key` fails loudly if the
  keyring is unavailable. `verify_api_key` is **`async` + `spawn_blocking`** (the threading rule:
  a 15 s offline timeout must not freeze the window) and hits `GET /v1/models` — authenticates
  without spending generation tokens. Wiring tests pin the return types (none is the key) and that
  `KeySource` serializes without the secret body (negative control: a `last4` that forgets to
  truncate turns the gate red). Measured keyring gate: `wiki/architecture/keyring-availability.md`.
- **Explain / models (ADR-014 T1, ADR-015; `anthropic.rs`, all `async` + `spawn_blocking`):**
  - `list_anthropic_models() -> Vec<ModelInfo>` — the **live** `/v1/models` list of what THIS key may
    use; the Settings model picker's options (rule #10: options measured, not hardcoded — so the menu
    can only offer a model the key can actually reach, and no wrong belief about the model lineup can
    reach it, because its source is the run, not our memory). `ModelInfo { id, display_name }`; **no
    price** (the endpoint doesn't return it, and hardcoding one is the recalled-constant anti-pattern
    ADR-014 (1a)).
  - `explain_selection(word, line, section) -> String` — the T1 explain. **Exactly three data fields**;
    the command has **no** parameter for the input file or coordinates (the bound is the type;
    `build_explain_prompt`'s `fn(&str,&str,&str)->String` signature is pinned by a wiring test).
    Reads the model from `settings` (`anthropic_model`, seeded `claude-sonnet-4-6`), not from the
    caller. Returns advice text — **writes nothing to the editor** (tier-zero: no insert path exists).
  - **Error causes are distinct (`status_error`, unit-tested):** `401` = key rejected, `404` = model not
    available to this key, other = generic API error, transport = offline (a normal mode, not a failure).
    A single "failed" would hide the cause. No logging of key or request/response body, even in debug.
- **MCP grant (ADR-027 decision 5, `commands/mcp.rs`; sync, short `BEGIN IMMEDIATE` transactions):**
  `mcp_create_grant(targets: Vec<String>, levels: Vec<String>, max_jobs: u32, max_in_flight: u32,
  expires_at: String) -> GrantView` (revokes the previous grant in the same transaction);
  `mcp_revoke_grant(id) -> GrantView` (idempotent); `mcp_get_grant() -> Option<GrantView>`;
  `mcp_level_from_job(job_id) -> String` ("this job's level", read back as its signature). The only
  way a grant is created; no MCP tool calls them. `GrantView` and the errors:
  `modules/mcp-server.md` "The grant commands".
- **MCP switch (ADR-027 M2 amendment item 2, `commands/mcp.rs`; `async`, the work in
  `spawn_blocking`):** `mcp_status() -> McpStatus` (advisory: `enabled: Option<bool>`, `holds_lock`,
  `serving`, `stopping_tasks: Option<usize>`, `connections`, `socket_path: Option<String>`,
  `reason: Option<String>`, `reads: McpReads { total, connections: [{ id, state: "open"|"closing",
  reads, by_tool }] }` — this instance's read calls since app start, ADR-027 M4 amendment item 2) and
  `mcp_set_enabled(on: bool) -> McpStatus` (writes `mcp_enabled`, its only writer, and runs one tick
  step at once). Off the main thread because a transition can take the lifecycle mutex, reconcile
  (≤250 ms busy wait), bind and `stat`. `mcp_status` takes neither the lifecycle mutex nor a
  connection's permit, and the gate's mutex only while a stop runs.
- **Settings → MCP (ADR-027 M4 amendment items 3 and 4, `commands/mcp.rs`):** synchronous
  `mcp_claude_jobs_summary() -> ClaudeJobsSummary { to_cancel, submitting }`,
  `mcp_list_audit(before_id: Option<i64>, limit: Option<u32>) -> AuditPage { rows, next_before_id }`
  (newest first, keyset on `id`, limit 50 by default and clamped to 1–200) and
  `mcp_audit_row(id: i64) -> AuditRowView` (`NotFound` for an unknown id); `async`
  `mcp_cancel_claude_jobs() -> ClaudeCancelReport { jobs, skipped_submitting }`, whose selection and
  per-job cancels run on the blocking pool, each through `commands::jobs::cancel_one_job` — the per-job
  body `cancel_job` runs too. Shapes and rules: `modules/mcp-server.md` "Settings → MCP's commands".
- **The Jobs row's retarget (ADR-027 M4d amendment, `commands/mcp.rs`):** `async`
  `retarget_mcp_draft(id, target: Option<String>) -> Retargeted { job, from, to, maxcore_before,
  maxcore_after, verdict }` (`target` null = this machine, else a profile id, as in `submit_job`) moves
  a PROPOSED Claude draft to another run target: its `%maxcore` re-fitted for the new target, P4
  recomputed, a `retarget` reason and an `app:retarget` audit row, all in one transaction after a
  lock-free preflight phase. Refusals (`Conflict` for a draft it may not move, `Invalid` for the stored
  target itself, `NotFound` / `Backend` for a missing or non-run-target profile). Rules:
  `modules/mcp-server.md` "Anton's retarget".
  - **Off the main thread.** The body runs in `off_the_callers_thread` (`spawn_blocking`): the preflight
    reads `/proc/meminfo` and `statvfs`, and the write waits for the `DbState` lock a poller step or a
    submit may hold. The command takes an `AppHandle` and reads `DbState` / `JobRunner` inside the task.
  - **It announces.** After the commit, outside the lock, it emits `job:status` for the job with its
    **unchanged** status (`mcp::retarget::retarget_and_announce` through `AppSink`, the one emitter of the
    event). No status changes, so no other event tells an open Jobs list or job detail to re-read the row;
    the `cancel_requested_at` writes emit for the same reason. A refused retarget wrote nothing and emits
    nothing. Chosen over a new event: every view of a job already re-reads on `job:status`.
- **SI codes (ADR-021 B12 amendment, item 2; `commands/si_codes_store.rs`, `async`):**
  `import_si_codes(csv_path, dry_run: bool) -> SeedReport { inserted, unchanged, reserved_missing_jobs:
  Vec<String>, prefixes_spanning_roots: Vec<String> }` — seeds `si_codes` from a study's `INDEX.csv`.
  Off the IPC thread (`spawn_blocking`, the `reparse_stale_jobs` pattern) under the SI run flag (below).
  The file is read before the DB lock is taken (≤ 16 MB, UTF-8, a BOM stripped), then `seed_conn` checks
  and writes in one `BEGIN IMMEDIATE`. Rules, refusals and the report: [group-export](group-export.md)
  "Stable SI codes".
- **The SI export (ADR-021 B12 amendment; `commands/si_export_run.rs`):**
  `si_export_plan(group_id) -> SiPlan { group_id, group_name, units: Vec<UnitPlan>, stale: Vec<SiStaleJob {
  job_id, title, code, reason }> }` (sync, read-only); `si_check_prefix(group_id, unit_id, typed) ->
  PrefixCheck { unit_id, typed, prefix, allowed, new, refusal, holder: Option<PrefixHolder { job_id, code,
  group_path }> }` (sync, read-only — the export's own per-unit rule on a typed prefix, `check_candidate`;
  the holder's code read from `si_codes`, its group path from `jobs` / `groups`); and `export_group_si(group_id,
  dest_parent, prefixes: {unit_id → prefix}, new_prefixes: Vec<String>, allow_stale: bool) -> ExportReport {
  export_dir, jobs, coded, new_codes, geometries, skipped_live, no_job_dir, drafts, stale_without_geometry }`
  (`async`, `spawn_blocking`). The export holds the `DbState` lock to read the rows and assign the codes,
  **releases it for the copy**, takes it again for the database-side comparison (it re-reads the codes, the
  jobs' existence and their `results` rows and fails if any changed meanwhile) and **releases it before the
  files are read back** (they are compared with the snapshot). Both path guards (the jobs root and the app
  data directory) run first. **One SI run at a time:** `export_group_si` and `import_si_codes` each claim one
  shared flag, `SI_RUN_RUNNING`, before their task starts (`claim_si_run` → `reparse::BulkRunGuard::
  acquire_or`, the guard generalised with a caller-supplied refusal; the bulk re-parse keeps its own flag and
  message); a second call while one runs is `AppError::Conflict("an SI export or a code import is already
  running; wait for it to finish")`, not queued. A bulk re-parse is not excluded (one during the copy fails
  the export loudly). Shapes, layout and checks: [group-export](group-export.md) "The SI export".
- **DB helpers** (`pub(crate)`, reused by the backend): `set_job_dir_conn`, `finalize_job_conn`
  (terminal status + `completed_at` + `error_message`, then `record_run_times_conn`),
  `set_job_results_conn`, `get_job_conn`, `update_job_status_conn` (its terminal arm also calls
  `record_run_times_conn`), `delete_job_conn` (see below).

### Deleting a job (`delete_job`, Phase 4.7.1 / ADR-019 boundary)

`delete_job(app, id)` is the one command that **permanently removes** a job: its DB row **and**,
guarded, its isolated `job_dir`. The contract, with the two ratified decisions:

- **Terminal-states-only.** A `Running` or `Queued` job is **refused** (`AppError::Backend`,
  "cancel it first") — terminating a live run is `cancel()`'s job, never delete's; there is **no
  killpg in the delete path**. All other statuses proceed (draft/completed/parsed/failed/cancelled).
- **DB+files, but the fs removal is guarded (rule #9).** The DB row is deleted first (under the
  lock, in `delete_job_conn`); only then, and only if a `job_dir` was recorded, does
  `local_backend::remove_job_dir` remove it — and **only if** `path_is_within(data_dir/jobs, dir)`
  holds (canonicalized root-or-descendant; a non-existent path or a symlink escape → refuse). Never
  `rm` an arbitrary path read from the DB. The removal is **best-effort**: the row is already gone,
  so a leftover dir is an `eprintln` warning, never a user-facing "delete failed". Exactly **one**
  `remove_dir_all` exists in this path, reached only through the guard.
- **FK cleanup is load-bearing, in one transaction, in this order** (FK enforcement is **ON** —
  `SQLITE_DEFAULT_FOREIGN_KEYS=1`, measured): (1) `UPDATE jobs SET source_ensemble_job_id = NULL,
  source_conformer_index = NULL WHERE source_ensemble_job_id = ?` — a DFT re-opt **child** that
  pointed at this GOAT source becomes a standalone job; (2) `DELETE FROM reaction_reference_jobs
  WHERE job_id = ?` — the reaction survives, losing only this reference; (3) `DELETE FROM jobs` —
  **cascades** to the `results` row (`results.job_id … ON DELETE CASCADE`; never deleted by hand).
  `jobs.pathway_id` points OUT and vanishes with the row (no orphan). Beside step (1), in the same
  transaction, `UPDATE jobs SET source_job_id = NULL WHERE source_job_id = ?` (ADR-031 §6): a job
  derived from this one keeps its `source_ref` (and an Unrecorded job its note) and loses only the id,
  so its card can still say "джерело видалено". A raw `DELETE FROM jobs` without these steps trips the
  RESTRICT FKs — proven by the **negative-control** tests `raw_delete_without_cleanup_hits_fk_constraint`
  (asserts `is_err()`; if enforcement were off it would go green wrongly) and
  `deleting_a_source_nulls_the_id_and_keeps_the_ref` (the raw delete of a lineage source fails with
  787; through `delete_job_conn` it succeeds and the child keeps its ref).
- **Jobs-survive both ways** — like `delete_reaction` (v13) and `remove_reference_job` (v14):
  deleting a job never deletes another job (the re-opt child is nulled, not cascaded) and never
  deletes a reaction (its reference row is dropped, the reaction stays).
- **Refused while Claude is submitting (ADR-027 M4 amendment, item 6; decided by Anton,
  2026-11-23).** A job with `mcp_state = 'submitting'` (between step A and step C of
  `create_job`) is refused with `AppError::Conflict("Claude is submitting job … ; it can be deleted
  once Claude's create_job ends, or once MCP is on and reconciles it")` —
  `mcp::steps::refuse_delete_while_mcp_submitting`, built on the predicate of
  `submit_refusal_for_mcp_state` so "submitting" has one definition. It is the **first** check in
  `delete_job_conn`, before the remote and local-live checks and before anything is touched. Without
  it a delete in the window removed the row and step C recorded `gone`, keeping the grant's charge.
  **There is one job-delete path:** `delete_job_conn` is the only place `DELETE FROM jobs` runs
  (production code), reached only through `delete_job_guarded`, the body of the `delete_job` command;
  the bulk delete is the Jobs screen's loop of `delete_job` (one refusal per row, reported in its
  summary); a group's delete re-parents its jobs, a server profile's delete nulls their `backend_id`,
  and neither deletes a job. **Check and delete are one critical section:** `delete_job_guarded` holds
  the `DbState` lock across the read and the delete, and every MCP step takes the same lock, so a job
  read with `mcp_state` NULL cannot become `submitting` before the delete lands (only step A sets it,
  in the insert's own transaction). A job a crash left in `submitting` stays undeletable until the
  reconciliation (`reconcile_submitting_conn`) clears it, which runs on the MCP lock's next
  acquisition, so only once MCP is on (the message names both ways out). The Jobs screen withholds
  Delete on the same predicate for **any** job with `mcp_state` set (a submitting draft, or a terminal
  job a crash left flagged: `rowActions`), so this refusal is the backstop, rarely the first thing
  seen. **A source pin keeps the path single:** `job_delete_pin_tests` scans the non-test sources
  under `src-tauri/src` and fails on a second `DELETE FROM jobs`, on `REPLACE INTO jobs` /
  `UPDATE OR REPLACE jobs` (they delete the row they replace), on a `jobs` column or table definition
  with `ON DELETE CASCADE` (a parent's delete would delete jobs; the rule reads `jobs` itself only,
  at a word boundary, so `jobs_archive` is another table, and a child such as `results` cascading
  from `jobs` is the reverse and allowed), or on the one delete moving out of `delete_job_conn`.
  The matcher reads string literals, joins a `concat!`, reads the file a production `include_str!` /
  `include_bytes!` / `include!` names (binary files lossily; a computed path fails the pin on
  purpose), and folds case, quotes (`"` `` ` `` `'` `[` `]`), schema qualifiers (`main.jobs`, also
  `main . jobs`), `/* */` and `--` comments and the whitespace escapes
  (`\n \t \r \x20 \u{20}`) before matching; a doc comment that names the statement
  is no hit. Test code is told apart by the `#[cfg(test)] mod name;` declarations (also
  `cfg(all(test, …))` and `#[path]`), the `#[cfg(test)] mod tests` tail, and a check of that tail
  that walks its items by character, so code after a module's closing `}` on the same line is
  refused. **Not covered (it is lexical):** SQL assembled at run time or by another macro
  (`format!`, `stringify!`, a `+` join, a file read at run time), a char literal inside
  `concat!`, a letter written as a non-whitespace escape (`\x6a`, `\u{6a}`), a comment marker
  (`--`, `/*`) inside an SQL string value (it can hide a later delete in the same literal), a
  cascade on a table other than `jobs`, a delete from outside `src-tauri/src`, a migration that
  deletes jobs by other means. **False positive:** the dot folding joins any `word . word`, so a
  prose string like "…delete from Settings. Jobs…" fails the pin (fail-safe); reword it.

Cargo controls (`commands::jobs`): `delete_job_removes_it_and_cascades_results`,
`delete_job_nulls_reopt_children`, `delete_job_drops_reference_rows`, `delete_job_returns_its_job_dir`,
`delete_job_absent_is_not_found`, `delete_job_refuses_running`/`_refuses_queued`,
`delete_job_conn_refuses_a_job_claude_is_submitting` and
`delete_job_guarded_refuses_a_job_claude_is_submitting_and_keeps_its_state` (the backstop),
`job_delete_pin_tests::a_job_row_is_deleted_in_exactly_one_place_and_never_replaced` (the pin), and the bite-verified
negative control above; plus `path_is_within_*` (descendant/root/sibling/parent/nonexistent/symlink)
in `local_backend`.

`open_job_folder` spawns the platform file manager (`xdg-open` / macOS `open` / Windows
`explorer`) — an app-defined command, so no capability entry is needed. The frontend `listen`s to
events (allowed by the `core:default` capability) and filters by `job_id`.

**Pollable-path rule for new commands ([ADR-014](../architecture/adr-014-ai-integration-boundary.md)
(4)).** The threading rule below makes every long operation *event-driven*, but a future MCP client
(T3) does **not** listen to Tauri events — so **every new compute-spending command must also expose a
*pollable* path to its status/result, not only an event**. `submit_job` already satisfies this via
`get_job`; `xtb_optimize` does **not** (it emits only `xtb:done` / `xtb:error`, no status query). That
gap is a **named debt**, not fixed here — retrofitting `xtb_optimize` is out of scope for the ADR-014
documentation unit and touches no code. `crest_grow` has the same gap (emits only `crest:done` / `crest:error`; found in the
[ADR-027](../architecture/adr-027-mcp-orchestration-server.md) survey), so neither is exposed over MCP
until it has a pollable path.

## The threading rule — a long operation NEVER lives inside a synchronous command

A `#[tauri::command] fn` executes on the **main thread**, which on Linux is the GTK/WebKitGTK UI
thread. Anything slow inside it freezes the window for the whole duration AND starves every other
command (a separate cancel command can't be delivered while the main thread is busy). **The pattern
is: a starter command that validates + reserves state + RETURNS immediately, the actual work in
`std::thread::spawn`, and results/errors reported to the frontend as events** (`app.emit`,
`<domain>:<kind>` payloads). Two places apply it:

- **`drive_job`** (`local_backend.rs`) — `submit_job` returns at once; a spawned thread tails ORCA's
  stdout and emits `job:log` / `job:status` / `job:convergence`.
- **`xtb_optimize`** (`xtb.rs`) — a starter; the run is off-thread and emits `xtb:done` /
  `xtb:error` (this was a synchronous command at first, froze the window, and made `xtb_cancel`
  undeliverable — the defect is invisible to `cargo test` and shows on the first click, so the
  acceptance step is a manual run in the real window; changed in `[2026-07-29] 2.5.5-fix`).

A bounded operation whose result the caller awaits uses the other form: an **`async` command** with its
work in `tauri::async_runtime::spawn_blocking` — `test_server_profile`, the MCP switch's
`mcp_status`/`mcp_set_enabled` (whose cores are tested from a plain thread for "the work never runs
on the caller's thread"), and `mcp_cancel_claude_jobs` (whose core is tested for "every cancel runs on
the blocking pool").

## Result extraction & convergence

On completion, `drive_job` runs `result_extraction::{extract_final_energy, extract_wall_time}` over
a 64 KB output tail and stores them via `set_job_results_conn` **before** the terminal `job:status`.
The incremental `convergence.rs` parser feeds off the same stdout stream. Full detail in
`wiki/modules/parser.md`.

## Output search & viewer content (`output_search.rs`)

- **`search_job_output(id, opts: SearchOptions) -> SearchResult`** — streaming search of a job's
  `output.out` (`regex` / `case_sensitive` flags). `search_output` reads line by line through a
  `BufReader`, holding only an optional context ring buffer, the matches awaiting trailing context,
  and the capped result list — **never the whole file** (domain rule #5). Single pass, matches
  finalized in line order, leftovers flushed at EOF. Measured: **431 KB / ~8600 lines in ~3 ms**.
  Empty result (not an error) when the job has no dir/output; empty query → empty result.
- Each `OutputMatch` carries `line_no`, the matched `line`, and the hit's **1-indexed char column
  range `col_start`/`col_end`** (exclusive end — Monaco range semantics). Context
  (`context_before`/`context_after`) is **opt-in** via `SearchOptions.context_lines` (the viewer
  passes `0`, saving ~2500 lines of payload at 500 hits). **`MAX_MATCHES = 500`** caps returned
  matches while `total` counts every hit (so the UI says "500 of 637"; `truncated = total >
  matches.len()`).
- **Matcher:** regex via `RegexBuilder.case_insensitive(!case_sensitive)` (invalid pattern →
  `AppError::Backend("invalid regular expression: …")`) → first `Match` byte range → char columns;
  else literal `find` with the needle lowercased **once** up front for the case-insensitive path
  (positions taken in the lowercased line — 1:1 for ASCII, which all ORCA output is).
- **`read_job_output_for_viewer(id) -> OutputContent { content, first_line_no, total_lines,
  truncated }`** — the file for the Monaco viewer, **capped to the last `MAX_VIEWER_LINES` (300 000
  ≈ 30 MB)**: streams line by line into a `VecDeque` that evicts the oldest past the cap, so a
  hundreds-of-MB file is never held whole. Keeps the **tail** and reports `first_line_no` (`> 1` iff
  truncated) so the viewer shows absolute line numbers and hits still map.
- **`read_job_ensemble(id) -> String`** — reads a GOAT job's `input.finalensemble.xyz` (the fixed
  `input.inp` name gives a fixed ensemble name — `wiki/orca/goat.md`) whole; unlike `output.out` it
  is tiny (a multi-frame xyz of one small fragment), capped at `MAX_ENSEMBLE_BYTES` (8 MB)
  defensively. Empty string (not an error) when there's no dir/file or it isn't a GOAT run.
- **Presets (`SEARCH_PRESETS`, `id/label/query/regex/case_sensitive/description`)** — wording
  verified against real ORCA 6.1 output (`orca/output-files.md`). Two correctness points:
  - **`errors` is case-SENSITIVE** (`ERROR|error termination|aborting|ABORTING`) — a
    case-insensitive `error` matches the benign `DIIS Error` / `Startup error` printed on every SCF
    (12+ hits in a *successful* run; the case-sensitive query fires **0×** across 12 real
    successful outputs). This is why `SearchPreset` carries a per-preset `case_sensitive` flag.
  - **`imaginary` = literal `imaginary mode`**, NOT bare `imaginary` (which hits `imaginary
    perturbations`, a CPHF count in every Freq run); it matches ORCA's real `***imaginary mode***`
    marker on a saddle point.

## Sidecar lifecycle & the stale-sidecar handshake (`sidecar.rs`)

`SidecarManager` picks a free port, spawns uvicorn, health-polls on a background thread, and kills
it in the exit flow (after `terminate_on_exit`, off the main thread) + `Drop`. `Health` has `Healthy` / `Stale` / `Down`: `health_check` reads the
`/health` body's `version` and sets `Healthy` vs `Stale` via `version_at_least(actual, expected)` —
a pure, unit-tested **component-wise numeric** compare against `EXPECTED_MIN_SIDECAR_VERSION`
(`"0.2.0"`); a string compare would lie (`"0.10.0" < "0.9.0"`). An unparseable version is treated
as stale, never healthy. `SidecarStatus` carries `version` + `expected_version`. Debug builds launch
uvicorn with `--reload`; `start` sets the child's **own process group** (`CommandExt::process_group(0)`)
and `stop`/`Drop` `kill_process_tree` → `killpg(SIGTERM)` → grace → `killpg(SIGKILL)`, so the
`--reload` worker child isn't orphaned. The rule and its rationale are in `wiki/modules/sidecar.md`
+ `wiki/debugging/005`.

**Rust → sidecar calls.** Besides `/health`, Rust calls one endpoint itself: `POST /smiles-to-3d`, from
`mcp::sidecar_smiles::SidecarSmiles` (ADR-027 decision 4; the frontend calls the sidecar directly for
everything else). It takes the port from `SidecarStatus`, refuses when no port is known or the
sidecar is `down`, bounds the call (5 s connect, 30 s total), and checks the reply in our terms before
it becomes a geometry: integers, at least one atom, multiplicity 1, one strict xyz frame, known
elements, finite coordinates (`modules/mcp-server.md` "The SMILES call"). It blocks, so its caller
runs it off the main thread: the `create_job` tool reaches it through `mcp::server::wiring::AppSmiles`
(the sidecar's status read at the moment of the call) inside its task on Tauri's blocking pool; no
Tauri command calls it.

## xTB pre-optimization (`xtb.rs`)

Standalone GFN2-xTB relaxation of a scene while holding the user's constraints, so the geometry
handed to ORCA is already sensible. **In Rust, not the sidecar** (ADR-009): Rust owns process
spawning (isolation rule #3, kill-the-group `debugging/004`), and the binary path is a setting.
Tool details: `wiki/orca/xtb.md`.

- **`xtb_path`** setting (seeded `'xtb'`, a `settings` row like `orca_path`; never bundled — #7).
  `xtb_version` runs `<path> --version` and parses the banner for the Settings "Check" button;
  `resolve_binary` turns a bare name into an absolute path via `$PATH`. **`crest_path`** is the sibling
  setting for CREST (Stage F, default `/opt/crest/crest`; `crest.rs::crest_path` reuses the same
  `resolve_binary`) — never bundled either (#7).
- **`xtb_optimize(xyz, charge, multiplicity, constraints, timeout_secs?) -> ()`** — a **starter**:
  it validates synchronously (multiplicity, parse xyz, resolve targets → an out-of-range index
  rejects here for immediate feedback), **reserves the single slot** (rejecting a concurrent run)
  with a `pgid: 0` placeholder, spawns the worker thread, and returns. `constraints` deserialize
  from the TS `Constraint` (0-based atoms; `valueText` ignored). The thread's `run_in_dir` resolves
  each target (explicit value, or the geometry's CURRENT value for a freeze-as-is).
  **`build_xcontrol` returns `Option<String>`** (`None` = no constraints); that one value decides
  both whether the `xcontrol` file is written AND whether `--input` is passed (`xtb_args`, a pure
  argv builder — an empty `--input` file **hangs** xtb, `wiki/debugging/006`), with every index
  **`+1`** (xtb is 1-based — `wiki/orca/xtb.md`). It runs
  `<xtb> input.xyz [--input xcontrol] --opt --gfn 2 --chrg <c> --uhf <mult−1>` by full path in an
  **isolated dir** (`<data>/xtb/<uuid>`) in its own process group, polls `try_wait` + the
  `cancelled` flag every 50 ms, and reads `xtbopt.xyz`. The result rides `xtb:done`, an error
  `xtb:error`.
- **Completion anchored on RESULTS, not the binary's last words (2b-hotfix, `debugging/012`).**
  `classify_completion` (pure, tested on real fixtures): success = an optimized geometry present +
  parseable **and NO `FAILED TO CONVERGE GEOMETRY OPTIMIZATION`** line (scanned over the whole
  size-capped log — the marker can sit hundreds of lines from the end). Measured on xtb 6.6.1: both
  `normal termination` (stderr, buried ~41 lines deep on a clean run) and the exit code (0 even on
  non-convergence) **lie in both directions**, so they are **named diagnostics, never gates**.
  Non-convergence → a named error quoting the FAILED line + iteration count; artifacts **kept** so the
  user can inspect the (non-optimized) geometry — it is not applied. GOAT (`! XTB GOAT` via ORCA) does
  not share this gate.
- **Post-conditions INSIDE the command** (the price of a missed error is the wrong geometry into a
  multi-hour ORCA run): atom count unchanged; element sequence unchanged positionally; **each
  constraint held within tolerance** (`check_held`: 0.1 Å distance / 5° angle / 0.01 Å `$fix`; the
  distance tolerance is measured — realistic hold 0.011 Å at force constant 1.0). Any breach →
  `AppError::Backend` with a diagnostic. The held-check also catches an index-base mistake: a wrong
  `+1` constrains a different pair and the intended one drifts past tolerance.
- **Isolation + cleanup + kill (rule #3, `debugging/004`).** The slot is freed in the thread
  unconditionally right after `run_in_dir`. The scratch **dir cleanup is split**:
  `keep_dir_for_diagnostics(succeeded, cancelled)` → **remove on success and on user-cancel, KEEP on
  any other failure** (timeout / non-zero exit / post-condition breach / parse error). Rule #3 is
  about clearing ORCA-style scratch *litter* on success — it is NOT a licence to delete the
  *evidence* when a run fails, which is exactly when `xtb.out` (the only record of where xtb spent
  its time) is needed. The kept dir's path rides the `xtb:error` payload (`dir`) and the UI shows it
  as copyable text; the error message also carries the **last ~20 lines of `xtb.out`** via the
  shared `read_tail_lines` (bounded tail, rule #5 — one tailer: it and the MCP `read_output` tool both
  go through `read_tail_window(path, max_lines, max_bytes)`, 8 MB for this one, 256 KiB for the
  tool, and the read never passes `max_bytes` even while the file grows). **Accumulation** is bounded: kept
  dirs are pruned to the **`KEEP_DIAGNOSTIC_DIRS` (5) newest at startup** — `dirs_to_prune` (pure +
  tested) sorts by mtime and returns all but the newest N; `prune_diagnostic_dirs` runs off-thread
  in setup. Newest-kept means a **just-failed run's dir is never pruned** by the next launch. No
  setting.
- **Live progress.** The poll loop also reads the `xtb.out` tail ~once a second (same
  `read_tail_lines`) and emits `xtb:progress { cycle }` on each new optimization cycle — so a stall,
  even a pre-first-cycle startup hang, is visible at once instead of after minutes of silence.
- **Cancel is non-blocking.** The single-slot `XtbRunner` holds only the `cancelled` flag (`Some` =
  busy); **`xtb_cancel` just sets the flag and returns** — it runs on the main thread and must not
  block, and `terminate_job` sleeps up to ~12 s. The **worker thread's poll loop** (holding the
  pgid + dir locally) sees the flag within 50 ms and does the actual `terminate_job` (killpg
  SIGTERM→grace→SIGKILL + **cwd sweep**, the ORCA primitives made `pub(crate)` — one copy) on its
  own thread. It's a helper, not a queued job — just not blocking the UI thread on the run OR the
  cancel.

## Events emitted

`job:status(job_id, status)`, `job:log(job_id, lines)` (batched every 50 lines / 100 ms),
`job:convergence(job_id, event)`; `xtb:done` / `xtb:error` / `xtb:progress { cycle }`;
sidecar status via `SidecarStatus` polling.

## Conventions & quirks

- Every command returns `Result<T, AppError>` (thiserror); no `.unwrap()` outside tests.
- `dirs` crate is used for the data dir (per the task spec) rather than Tauri's `app.path()` API —
  harmless; consolidate later if desired.
- Dependencies added along the way: `uuid` (v4), `regex`, `libc` (Unix-only, for `killpg`).
