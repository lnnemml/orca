//! SQLite storage: open the single `orcastudio.db` and run migrations.
//!
//! Per ADR-004 the whole app is backed by one SQLite file in the user data
//! directory. Phase 0 only needs a `settings` key/value table.

use std::path::Path;

use rusqlite::Connection;

use crate::error::AppError;

/// Current schema version. Bump this and add a migration arm when the schema
/// changes.
///
/// - v1: `settings` key/value table (Phase 0).
/// - v2: `jobs` table — job model + state machine (Phase 1).
/// - v3: `molecules` table — persistent molecule library (Phase 2.3).
/// - v4: `jobs.scene_json` — SceneFragment snapshot, written once at create time
///   (Phase 2.5, ADR-008 #5). A nullable annotation over `input_content`, which
///   stays authoritative for geometry.
/// - v5: `results` table — parsed `.property.txt` (Phase 3, ADR-012). Narrow typed
///   columns for the card + one JSON column with per-atom arrays stored WITH their
///   element order. One row per job (`job_id` PK), upserted idempotently.
/// - v6: `results.imaginary_count` — negative-frequency count from `.hess` (unit
///   3.6). A narrow column the job list sorts by and the minimum/TS warning stands
///   on; NULL when a job has no `.hess`.
/// - v7: `results.homo_lumo_gap_eh` — HOMO/LUMO gap from `orca_2json` (unit 3.7);
///   the card shows it and the list will sort by it. NULL without an ORCA `.gbw`.
/// - v8: backfill `jobs.energy` from `results` (unit 3.9); a data migration, not a
///   schema change.
/// - v9: `manual_sections` + `manual_fts` (external-content FTS5) + `manual_provenance`
///   — the ORCA manual index (Phase 4.3, ADR-013). First tables the manual owns.
/// - v10: `jobs.index_map_json` — the serialized `IndexMap<OrcaIndex>` minted at
///   `create_job` (Phase 4.2, ADR-016 unit 1e). Nullable and additive; in unit 1d
///   EVERY row is NULL and the parser derives an identity map from the input
///   coordinate block instead (`results::job_index_map`). The column exists now so
///   the 1e minting has a home and this migration is not on 1e's critical path.
/// - v11: `jobs.scene_log_json` — the serialized operation log (ADR-017 unit 2b),
///   co-written with `scene_json` at `create_job`. Nullable and additive; "New
///   iteration" restores it, cross-checked against the snapshot.
/// - v12: `molecules.is_reagent` — a role flag (Phase 4.2 tail-2) so the molecules
///   table doubles as the user reagent catalog: a user-saved reagent is a molecules
///   row with `is_reagent = 1` plus its (mandatory) `charge`. Existing rows default
///   to 0 (not reagents), so the molecule library is unchanged. Guarded ALTER.
/// - v13: `reactions` + `pathways` tables and a nullable `jobs.pathway_id` (Phase 4.5
///   Stage C1, ADR-007 as amended). Jobs are the work; reactions/pathways are grouping
///   metadata — deleting a reaction/pathway NEVER deletes a job (the Rust commands null
///   `pathway_id` instead). Normalized: a job carries `pathway_id` ONLY (reaction derived
///   via `pathways`), no `reaction_id` on jobs. Nullable FK = standalone jobs unchanged.
///   Referential integrity is enforced BOTH by SQLite (FK enforcement is ON in this
///   build — `SQLITE_DEFAULT_FOREIGN_KEYS=1`, measured; see the v14 note) AND by the
///   commands (existence checks for clean `NotFound` errors, child-first delete order).
///   [Corrected 2026-08-09: this note previously claimed enforcement was off — wrong,
///   it contradicts the measured v14 reality.]
/// - v14: `reaction_reference_jobs` — the summed reactant reference for absolute barriers
///   (Phase 4.5 Stage C2b-2a, ADR-018). A lean join table: `(reaction_id, job_id)` PK, both
///   `REFERENCES` clauses (actively enforced — the bundled SQLite is built with
///   `SQLITE_DEFAULT_FOREIGN_KEYS=1`, measured; the commands additionally check existence for
///   clean `NotFound` errors and order deletes child-first). A reaction has 0+ reference
///   jobs whose parsed final energies SUM to E(ref); the sum is computed on demand from the
///   authoritative `results` tier, NEVER cached on `reactions` (no two-sources-of-truth
///   drift). Same jobs-survive rule as v13: deleting a reaction removes its reference rows,
///   the referenced jobs stay standalone. Additive + idempotent (CREATE IF NOT EXISTS).
/// - v15: two nullable `jobs` FKs — `source_ensemble_job_id` (TEXT) + `source_conformer_index`
///   (INTEGER) — tagging a DFT re-opt child back to the GOAT ensemble job + conformer it came
///   from (Phase 4.5 Stage D unit D2a). NO new table: the conformer set of a fan-out is DERIVED
///   by `GROUP BY source_ensemble_job_id` in D2b (Fork 1), never stored. Both nullable + additive
///   → every pre-existing job is a standalone job with both NULL. Jobs-survive: deleting the source
///   GOAT job nulls the link (in the commands), never cascades to the children. Guarded ALTER
///   (column_exists, like v10/v11). The REFERENCES clause documents intent, as elsewhere.
/// - v16: `groups` table (adjacency-list tree) + a nullable `jobs.group_id` (Phase 4.7.2,
///   ADR-019). Job groups are a **tree of metadata in SQLite, never a filesystem hierarchy** —
///   a job keeps its isolated `job_dir` (rule #3) wherever it sits; moving a job is `UPDATE
///   jobs.group_id`, zero fs ops. `groups(id, name, parent_id NULL REFERENCES groups, created_at)`;
///   `parent_id` is **NOT** `ON DELETE CASCADE` (a cascade would destroy a subtree — the opposite
///   of the promotion ADR-019 Decision 3 mandates; delete-with-promotion is done in the command).
///   `jobs.group_id … ON DELETE SET NULL` (one group per job — a tree, not tags). Both nullable +
///   additive → every pre-existing job is ungrouped (`group_id` NULL). Guarded ALTER (column_exists,
///   like v10/v11/v15). The `group_id` axis is ORTHOGONAL to pathway_id / source_ensemble_job_id /
///   reference rows (ADR-019 Decision 5).
/// - v18: server profiles for remote execution (Phase 5 unit 5.1, ADR-023). A NEW
///   `server_profiles` table (the flat `settings` k/v store is unsuitable for a
///   multi-row entity with typed, per-profile columns) + a nullable `jobs.backend_id`.
///   `backend_id` is a **nullable FK to `server_profiles(id)`, `NULL = local` backend** —
///   the exact v13 `pathway_id` precedent: NO `'local'` profile row, NO backfill, every
///   pre-existing job stays local (`backend_id` NULL). Verified specs (connection-test,
///   ADR-023 rule-#10 measurement) are DISCRETE typed columns (`orca_version`,
///   `openmpi_version`, `core_count`, `verified_at`), never a JSON blob; the profile
///   usability gate is `verified_at IS NOT NULL` (a profile that has not passed the
///   connection-test is not a run target). `ON DELETE SET NULL` is enforced on the
///   init_db connection (bundled SQLite compiles `SQLITE_DEFAULT_FOREIGN_KEYS=1` — see
///   `commands::reactions`), but deletion also nulls children explicitly in the Rust
///   command (jobs-survive, like v13/v16) so a job NEVER dies with its profile even on
///   a connection where the PRAGMA is off. Additive + idempotent: CREATE IF NOT EXISTS,
///   column_exists-guarded ALTER.
/// - v19: two `server_profiles` columns (Phase 5 unit 5.1 Part B, ADR-024 n items 1 and 3).
///   `slot_count INTEGER NOT NULL DEFAULT 1 CHECK (slot_count = 1)`: a profile has ONE
///   `core_mask` and Decision b needs one disjoint mask per slot, so until parallel slots are
///   measured a profile has exactly one slot and the database rejects any other value;
///   existing rows backfill to 1. `availability_window TEXT NULL`: `HH:MM-HH:MM` in the
///   laptop's local time, validated on write (`models::server_profile::validate_window`); NULL = no window.
///   Guarded ALTERs (column_exists), like v10/v11/v15.
/// - v20: the job coordinates of a remote job (Phase 5 unit 5.3, ADR-024 o item 1 / n 6b):
///   `jobs.remote_host`, `jobs.remote_job_dir` (absolute, `<root>/jobs/<job_id>`) and
///   `jobs.remote_socket`, nullable TEXT, written once at submit and never rewritten from the
///   profile. **A job is remote iff its coordinates are non-NULL** ([`Job::is_remote`]); every
///   local-only query filters `remote_host IS NULL`. A CHECK on the last column keeps the three
///   all-NULL or all-set, so `remote_host IS NULL` and "no coordinates" can never disagree.
///   Existing rows stay local (all NULL). Guarded ALTERs (column_exists).
/// - v21: a remote job's pending cancel (Phase 5 unit 5.4a, ADR-024 o22.2), so a cancel survives a
///   quit and a closed laptop. `jobs.cancel_requested_at` (the user asked) and
///   `jobs.cancel_sent_at` (a delivery is about to run `cancel.sh`), nullable TEXT in **UTC, laptop
///   clock** (`datetime('now')` is UTC — measured, `tests::sqlite_datetime_now_is_utc_under_a_non_utc_tz`),
///   only ever displayed. Three CHECKs, in the v20 form (an ADD COLUMN CHECK naming earlier
///   columns): `cancel_requested_at` only on a remote `queued`/`running`/`cancelling` job;
///   `cancel_sent_at` only where `cancel_requested_at` is set; `cancelling` only on a remote job.
///   Every terminal write of a remote row NULLs both in the same statement
///   (`finalize_job_conn`, `ssh_backend::mark_cancelled_conn`), so a forgotten NULL is a failed
///   write, never a silent breach. Existing rows: both NULL. Guarded ALTERs (column_exists).
/// - v22: a remote job's pending submit (Phase 5 unit 5.4c, ADR-024 o23.5): `jobs.submit_pending_since`,
///   nullable TEXT in **UTC, laptop clock** — when a submit the user started was first refused for
///   the slot (slot busy / slot check error); the poller re-checks such a row every status period
///   and submits it once the slot frees. One CHECK in the v21 form: only on a remote `queued` job.
///   Every terminal or `cancelling` write NULLs it in the same statement (`finalize_job_conn`,
///   `ssh_backend::mark_cancelled_conn`, the poller's `record_cancelling` and `record_delivered`),
///   so a forgotten NULL there is a failed write; the two `queued`-keeping writes that end the
///   pending state (`record_delivered`'s unchanged-status branch, `record_ended_first`) are pinned
///   by tests. Existing rows: NULL. Guarded ALTER (column_exists).
///
/// - v23: the host facts of a server profile (Phase 5 unit 5.5, ADR-024 o26.6):
///   `server_profiles.mem_total_kib` (`MemTotal` of `/proc/meminfo`, **KiB** — the file's `kB`,
///   memory.md), `server_profiles.disk_avail_bytes` (`df --output=avail -B1` of the root, bytes) and
///   `server_profiles.host_facts_at` (UTC, laptop clock), nullable, no CHECK. Written **only** inside
///   `set_profile_verified_conn`'s target-bound `UPDATE` (each fact NULL when its read failed — old
///   values are never kept; `host_facts_at` set when at least one was read), NULLed with the stamp
///   by `clear_verified`. Recorded, never gating. Existing rows: NULL. Guarded ALTERs (column_exists).
///
/// - v24: the MCP orchestration server's state (ADR-027 decision 5, unit M1b). Additive only:
///   - four `jobs` columns. `origin TEXT NOT NULL DEFAULT 'user' CHECK (origin IN ('user','mcp'))`,
///     so every existing row reads `'user'`. `mcp_reasons` (JSON, nullable): why an MCP job was
///     proposed or refunded. `grant_id` (nullable FK to `mcp_grants(id)`, no `ON DELETE`: a grant
///     is never deleted, only revoked) with `CHECK (grant_id IS NULL OR origin = 'mcp')`.
///     `mcp_state` with `CHECK (mcp_state IS NULL OR (mcp_state = 'submitting' AND grant_id IS NOT
///     NULL))`: only a charged MCP job can be in the step-B window;
///   - `mcp_grants`: one row per grant. `charged_jobs` is a **stored** counter (`CHECK (charged_jobs
///     >= 0 AND charged_jobs <= max_jobs)`); only step A increments it and only a refund decrements
///     it, so deleting a job never re-opens the budget. At most one grant is unrevoked, enforced by
///     the **expression** partial unique index `mcp_grants_one_unrevoked ON
///     mcp_grants((revoked_at IS NULL)) WHERE revoked_at IS NULL`. The column form `(revoked_at)`
///     would enforce nothing, because NULLs are distinct in a UNIQUE index
///     (`tests::the_column_form_index_would_enforce_nothing`);
///   - `mcp_audit`: one row per **disposition or outcome**, not per tool call (ADR-027 M3 amendment,
///     item 3): each classifier disposition, step C's outcome, the reconciliation's outcome, and
///     the M3b rows of item 1 (`cancel_job`'s refusal or pre-row and its outcome row, `create_group`'s
///     row); a call that ends before classification (or before the M3b pre-check or insert) has no
///     row. `disposition` is NULL on an outcome
///     that is not a disposition; `reasons` is a JSON array of `McpReason` (the encoding table is
///     in `mcp::audit`). `args` is bounded by a CHECK
///     ([`MCP_AUDIT_ARGS_MAX_CHARS`]); `job_id` and `grant_id` carry no FK, so the audit outlives
///     a deleted job.
///
///   Guarded ALTERs (column_exists) and `IF NOT EXISTS`. Each CHECK names only its own column and
///   earlier new ones (the v20 form). Existing rows: `origin = 'user'`, the rest NULL.
///
/// - v25: the target an MCP job was assembled for (ADR-027 M4c amendment, item 2). One `jobs` column,
///   `mcp_target TEXT CHECK (mcp_target IS NULL OR (origin = 'mcp' AND mcp_target <> ''))`: `local`
///   or a server profile id, the `target_text` of the `Target` whose `%maxcore` step A wrote into the
///   input. Written by step A (`mcp::steps::decide_with`'s insert), in its `BEGIN IMMEDIATE`
///   transaction, for a PROPOSED and a SUBMITTED job; copied by an automatic retry (ADR-024 o29);
///   rewritten only by Anton's retarget (`mcp::retarget`, ADR-027 M4d amendment), which re-fits
///   `%maxcore` in the same transaction (a step-C refund and the reconciliation leave it).
///   `submit_job` refuses an MCP draft on any other target, a draft whose value is NULL, and one
///   whose profile is gone (`mcp::steps::refuse_off_target_conn`); each draft→queued transition
///   re-checks a mismatch (`mcp::steps::refuse_target_mismatch_conn`). Nullable,
///   because every existing MCP row stays NULL (no backfill: such a draft is not runnable). No FK: a
///   deleted profile leaves the value, and the run refuses. Guarded ALTER (column_exists, on `origin`,
///   which the CHECK names). Existing rows: NULL.
///
/// - v26: molecules in the group tree (ADR-030 §5, unit U3). One `molecules` column,
///   `group_id TEXT REFERENCES groups(id) ON DELETE SET NULL`, the v16 `jobs.group_id` form: one
///   group per molecule, `NULL` = no project. `delete_group_conn` promotes a deleted group's
///   molecules to its parent explicitly, before the row delete, exactly as it promotes jobs;
///   `ON DELETE SET NULL` is only the fallback for a row removed outside that command. Reagents
///   (`is_reagent = 1`) stay ungrouped: `move_molecules` refuses them. Guarded ALTER (column_exists
///   on `molecules.id` and on the column itself). Existing rows: NULL (no backfill).
///
/// - v27: geometry lineage (ADR-031 §1, unit L2). Three nullable `jobs` columns and one index:
///   `source_ref TEXT` (the canonical lineage ref, `lineage::LineageRef`'s `Display`);
///   `source_job_id TEXT REFERENCES jobs(id) CHECK (source_job_id IS NULL OR source_ref IS NOT NULL)`
///   (`f(source_ref)` or NULL; no `ON DELETE`: `delete_job_conn` nulls it, and a path that forgets
///   fails on the FK with 787); `source_note TEXT CHECK (source_note IS NULL OR (source_ref IS NULL AND
///   length(CAST(source_note AS BLOB)) <= 500))` (why a claimed source was not recorded, at most 500
///   bytes); `idx_jobs_source_job ON jobs(source_job_id)`. The CHECKs are the v20 form — each names
///   only its own column and earlier new ones — so a job is in exactly one of the three states of
///   `lineage::SourceStamp` in the database too. Schema only: the re-opt and MCP backfill is the
///   checked pass `lineage::backfill::backfill_sources_conn`, never this migration's SQL (F5). Guarded
///   ALTERs (column_exists, on `jobs.id` and per column). Existing rows: all three NULL (None).
///
/// - v28: real run times (ADR-024 o28, unit A10). Three nullable `jobs` columns: `run_started_at
///   TEXT`, `run_ended_at TEXT` and `run_clock TEXT CHECK ((run_clock IS NULL AND run_started_at IS
///   NULL AND run_ended_at IS NULL) OR (run_clock IS NOT NULL AND run_clock IN ('laptop','server') AND
///   run_started_at IS NOT NULL AND (run_ended_at IS NULL OR run_ended_at >= run_started_at)))` — the
///   CHECK on the last added column, naming the earlier two (the v20 form). `run_clock IS NOT NULL` is
///   explicit because a CHECK passes on NULL and `NULL IN (…)` is NULL (o28 item 1's original text,
///   corrected in the ADR, admits a start with no clock without it — measured). A pair is all-NULL, a start alone, or a start and a
///   later end, both on the host `run_clock` names (Decision j); never an end without a start. Times
///   are naive-UTC `YYYY-MM-DD HH:MM:SS`, formatted by SQLite's `datetime(?, 'unixepoch')`. Written
///   only by `run_times::record_run_times_conn` (the terminal writers and the backfill), never by this
///   migration. Guarded ALTERs (column_exists, on `jobs.id` and per column). Existing rows: all three
///   NULL.
///
/// - v29: one automatic retry of a job lost to a server restart (ADR-024 o29, unit A8). Two `jobs`
///   columns, one index and one `server_profiles` column: `jobs.retry_of_job_id TEXT` — **no FK**
///   (the `mcp_audit.job_id` precedent: the link outlives a deleted original, and `get_job` serves
///   null for an id that is gone); `jobs.auto_retry INTEGER NOT NULL DEFAULT 0 CHECK (auto_retry IN
///   (0,1))`, 1 only on a row the poller created as a retry — the "never a retry of a retry" rule
///   reads it, so deleting an original can never make its retry eligible again;
///   `jobs_one_retry`, a UNIQUE partial index on `retry_of_job_id` (`WHERE retry_of_job_id IS NOT
///   NULL`): a job is retried at most once, whatever the code above it does; and
///   `server_profiles.auto_retry_lost INTEGER NOT NULL DEFAULT 1 CHECK (auto_retry_lost IN (0,1))`, the
///   per-profile switch (default on). It is **not** a target field: changing it keeps the
///   verification stamp. Written only by `poller::retry::create_retry_conn` (the two `jobs` columns,
///   in the Lost transaction) and the profile commands (the switch). Guarded ALTERs (column_exists, on
///   the table and per column) and `IF NOT EXISTS`. Existing rows: `retry_of_job_id` NULL,
///   `auto_retry` 0, `auto_retry_lost` 1 — the column defaults; the arm fills nothing.
///
/// - v30: stable SI codes (ADR-021 B12 amendment, item 2). One table, `si_codes(job_id TEXT NOT NULL
///   PRIMARY KEY, prefix, number, assigned_at, source, UNIQUE(prefix, number))` — the code a job is
///   cited by, `"{prefix}-{number:03}"` (`commands::si_codes::SiCode`). The CHECKs pin the prefix to
///   1–8 of `[A-Z0-9]`, the number to an integer in `1..=999999999` (`typeof` refuses 1.5) and the
///   source to `'export'` or `'seed'`. **No FK**: a deleted job keeps its row, so its code is never
///   issued again. **Insert-only by the database**: `si_codes_no_update` and `si_codes_no_delete`
///   abort any UPDATE or DELETE, and `si_codes_no_conflict` aborts an INSERT whose job or code is
///   already present — the conflict-clause forms (`INSERT OR REPLACE`, `REPLACE INTO`, `INSERT OR
///   IGNORE`) included, which would otherwise replace a row without firing a delete trigger or drop
///   the insert silently (`db::tests::si_codes_*`). Written only by `commands::si_codes`
///   (the seed import now, the SI export in Part A2), with a plain `INSERT INTO si_codes`
///   (`si_codes_pin_tests`). The arm creates the table and the three triggers (`IF NOT EXISTS`) and
///   fills nothing; existing rows of every table are untouched.
///
/// Unit 5.4b takes **no** schema version (ADR-024 o25.3): the re-enqueue counter is the server's
/// `.reenqueue-1` claim, and the terminal `lost` status needs no CHECK (the status column has none)
/// — `finalize_job_conn` writes it and NULLs the pending columns as for any terminal state.
///
/// [`Job::is_remote`]: crate::models::job::Job::is_remote
const SCHEMA_VERSION: i64 = 30;

/// The v30 schema of `si_codes` (ADR-021 B12 amendment, item 2): the table, then the three triggers
/// that make it insert-only. `si_codes_no_conflict` is what closes the conflict-clause forms: a
/// `REPLACE` resolution deletes the conflicting row **without** firing a delete trigger (unless
/// `recursive_triggers` is on) and `OR IGNORE` drops the insert silently, but a `BEFORE INSERT`
/// trigger runs before either and its `RAISE(ABORT)` ends the statement (measured on the bundled
/// SQLite: `db::tests::si_codes_conflict_trigger_is_what_stops_replace`). This text is pinned
/// verbatim by `si_codes_pin_tests`: changing it means changing the pin.
const SI_CODES_V30_DDL: &str = "CREATE TABLE IF NOT EXISTS si_codes (
        job_id      TEXT NOT NULL PRIMARY KEY,
        prefix      TEXT NOT NULL CHECK (length(prefix) BETWEEN 1 AND 8 AND prefix NOT GLOB '*[^A-Z0-9]*'),
        number      INTEGER NOT NULL CHECK (typeof(number) = 'integer' AND number >= 1 AND number <= 999999999),
        assigned_at TEXT NOT NULL,
        source      TEXT NOT NULL CHECK (source IN ('export', 'seed')),
        UNIQUE (prefix, number)
    );
    CREATE TRIGGER IF NOT EXISTS si_codes_no_update BEFORE UPDATE ON si_codes
    BEGIN
        SELECT RAISE(ABORT, 'si_codes is insert-only');
    END;
    CREATE TRIGGER IF NOT EXISTS si_codes_no_delete BEFORE DELETE ON si_codes
    BEGIN
        SELECT RAISE(ABORT, 'si_codes is insert-only');
    END;
    CREATE TRIGGER IF NOT EXISTS si_codes_no_conflict BEFORE INSERT ON si_codes
    WHEN EXISTS (SELECT 1 FROM si_codes WHERE job_id = NEW.job_id OR (prefix = NEW.prefix AND number = NEW.number))
    BEGIN
        SELECT RAISE(ABORT, 'si_codes conflict: job or code already assigned');
    END;";

/// The longest `mcp_audit.args` the database accepts, in characters (the v24 CHECK). The writer
/// (`mcp::audit`) builds a bounded text below it, and cuts and marks anything over it.
pub(crate) const MCP_AUDIT_ARGS_MAX_CHARS: usize = 8192;

/// Open (creating if needed) `orcastudio.db` under `data_dir` and migrate it to
/// the current schema.
pub fn init_db(data_dir: &Path) -> Result<Connection, AppError> {
    std::fs::create_dir_all(data_dir)?;
    let db_path = data_dir.join("orcastudio.db");
    let conn = Connection::open(db_path)?;
    migrate(&conn)?;
    Ok(conn)
}

/// Apply migrations forward from whatever version the database is currently at
/// to [`SCHEMA_VERSION`]. Each step is additive and gated on the stored version,
/// so re-running on an up-to-date database is a no-op and an older database is
/// upgraded in place without touching existing data.
fn migrate(conn: &Connection) -> Result<(), AppError> {
    migrate_to(conn, SCHEMA_VERSION)
}

/// [`migrate`] stopping at `target`, which must lie in `23..=SCHEMA_VERSION`: every arm up to v23
/// runs, and each later arm (v24 … v30) only when `target` reaches its version. The
/// app always migrates to [`SCHEMA_VERSION`]; a lower target exists so a test can build a real v23 (or
/// v24 … v29) database that the later arms have **never** touched — a fixture built by migrating to the
/// current version and then dropping the later objects would already carry any damage those arms
/// did to existing rows (the M1b verifier's MED-1).
fn migrate_to(conn: &Connection, target: i64) -> Result<(), AppError> {
    if !(23..=SCHEMA_VERSION).contains(&target) {
        return Err(AppError::Internal(format!("migrate_to({target}): only 23..={SCHEMA_VERSION}")));
    }
    // --- v1: base settings table + seeds. Always ensured (idempotent). ---
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        INSERT OR IGNORE INTO settings (key, value) VALUES ('orca_path', '/opt/orca/orca');
        -- Standalone xtb for pre-optimization (Phase 2.5.5), NOT xtb-via-ORCA.
        -- Seeded to the common PATH location; the user sets the real path in Settings.
        INSERT OR IGNORE INTO settings (key, value) VALUES ('xtb_path', 'xtb');
        INSERT OR IGNORE INTO settings (key, value) VALUES ('schema_version', '1');
        -- CPU pinning (Phase 2, domain rule #8). Defaults to the Interactive
        -- preset; cpu_mask/cpu_nprocs are only consulted when cpu_preset=custom.
        INSERT OR IGNORE INTO settings (key, value) VALUES ('cpu_preset', 'interactive');
        INSERT OR IGNORE INTO settings (key, value) VALUES ('cpu_mask', '8-15');
        INSERT OR IGNORE INTO settings (key, value) VALUES ('cpu_nprocs', '8');
        -- Explain-with-Claude model (Phase 4, ADR-015): a price/sufficiency choice, so a
        -- settings row (not a const). Sonnet 4.6 is sufficient for explain. Review at its
        -- deprecation / when the live /v1/models list drops it (ADR-015 amendment).
        INSERT OR IGNORE INTO settings (key, value) VALUES ('anthropic_model', 'claude-sonnet-4-6');",
    )?;

    let mut version = current_version(conn)?;

    // --- v1 -> v2: jobs table (job model + state machine, Phase 1). ---
    if version < 2 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS jobs (
                id            TEXT PRIMARY KEY,
                title         TEXT NOT NULL,
                input_content TEXT NOT NULL,
                status        TEXT NOT NULL DEFAULT 'draft',
                job_dir       TEXT,
                energy        REAL,
                wall_time     REAL,
                error_message TEXT,
                created_at    TEXT NOT NULL DEFAULT (datetime('now')),
                started_at    TEXT,
                completed_at  TEXT
            );",
        )?;
        version = 2;
    }

    // --- v2 -> v3: molecules table (persistent molecule library, Phase 2.3). ---
    // Molecules are a standalone library for now; they are NOT linked to `jobs`
    // (no `molecule_id` FK) — that association arrives with Phase 4.5 (reaction
    // modeling).
    if version < 3 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS molecules (
                id           TEXT PRIMARY KEY,
                name         TEXT NOT NULL,
                formula      TEXT NOT NULL DEFAULT '',
                xyz          TEXT NOT NULL,
                charge       INTEGER NOT NULL DEFAULT 0,
                multiplicity INTEGER NOT NULL DEFAULT 1,
                tags         TEXT NOT NULL DEFAULT '',
                created_at   TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )?;
        version = 3;
    }

    // --- v3 -> v4: jobs.scene_json (SceneFragment snapshot, Phase 2.5). ---
    // A nullable annotation over input_content, written once at create time; the
    // input text stays authoritative for geometry (ADR-008 #5). Purely additive,
    // so jobs created before v4 simply carry NULL.
    if version < 4 {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN scene_json TEXT;")?;
        version = 4;
    }

    // --- v4 -> v5: results table (parsed .property.txt, Phase 3, ADR-012). ---
    // Per-atom arrays live in `data_json` WITH their element order, never a
    // position-keyed atom table (ADR-010). Purely additive; jobs parsed later.
    if version < 5 {
        create_results_table(conn)?;
        version = 5;
    }

    // --- v5 -> v6: results.imaginary_count (unit 3.6). ---
    // `create_results_table` already includes the column (current schema), so a
    // fresh v4→v5→v6 upgrade adds it in the v5 step; this guarded ALTER covers a
    // database that stopped at v5 before this column existed. Additive, nullable.
    if version < 6 {
        if !column_exists(conn, "results", "imaginary_count")? {
            conn.execute_batch("ALTER TABLE results ADD COLUMN imaginary_count INTEGER;")?;
        }
        version = 6;
    }

    // --- v6 -> v7: results.homo_lumo_gap_eh (unit 3.7). Guarded ALTER, as v6. ---
    if version < 7 {
        if !column_exists(conn, "results", "homo_lumo_gap_eh")? {
            conn.execute_batch("ALTER TABLE results ADD COLUMN homo_lumo_gap_eh REAL;")?;
        }
        version = 7;
    }

    // --- v7 -> v8: backfill jobs.energy from the AUTHORITATIVE results tier
    // (unit 3.9 defect 2). Jobs parsed before the header energy was sourced from
    // `results` have a NULL `jobs.energy` (the output.out tail regex missed the
    // final energy on a large molecule — measured 164 KB past the 64 KB window on
    // a 33-atom Freq) while `results.final_energy_eh` holds the real value. A
    // one-time data backfill (not a schema change): fill only the NULL ones from
    // their parsed result, so old jobs don't stay blank forever. Idempotent. ---
    if version < 8 {
        // Guarded: a real DB always has jobs.energy (created at v2), but some
        // migration-test fixtures stub `jobs` as `(id)` only — skip cleanly there.
        if column_exists(conn, "jobs", "energy")? {
            conn.execute_batch(
                "UPDATE jobs SET energy = (
                     SELECT r.final_energy_eh FROM results r WHERE r.job_id = jobs.id
                 )
                 WHERE energy IS NULL
                   AND EXISTS (
                     SELECT 1 FROM results r2
                     WHERE r2.job_id = jobs.id AND r2.final_energy_eh IS NOT NULL
                   );",
            )?;
        }
        version = 8;
    }

    // --- v8 -> v9: the ORCA manual index (Phase 4.3, ADR-013). manual_sections +
    // an external-content FTS5 mirror (no 4 MB body duplication — the retrieval gate
    // chose the raw body column, and A-variant hit@5 88% justifies external-content)
    // + a provenance row. First tables the manual owns. ---
    if version < 9 {
        create_manual_tables(conn)?;
        version = 9;
    }

    // --- v9 -> v10: jobs.index_map_json (Phase 4.2, ADR-016). Nullable, additive.
    // The IndexMap<OrcaIndex> minted at create_job (unit 1e) is serialized here; in
    // unit 1d every row stays NULL and the parser derives an identity map from the
    // input coordinate block. Guarded ALTER, like v6/v7. ---
    if version < 10 {
        if column_exists(conn, "jobs", "id")? && !column_exists(conn, "jobs", "index_map_json")? {
            conn.execute_batch("ALTER TABLE jobs ADD COLUMN index_map_json TEXT;")?;
        }
        version = 10;
    }

    // --- v10 -> v11: jobs.scene_log_json (Phase 4.2, ADR-017 unit 2b). Nullable,
    // additive. The serialized operation log, co-written with scene_json at
    // create_job; "New iteration" restores it, cross-checked against the snapshot.
    // Guarded ALTER, like v6/v7/v10. ---
    if version < 11 {
        if column_exists(conn, "jobs", "id")? && !column_exists(conn, "jobs", "scene_log_json")? {
            conn.execute_batch("ALTER TABLE jobs ADD COLUMN scene_log_json TEXT;")?;
        }
        version = 11;
    }

    // --- v11 -> v12: molecules.is_reagent (Phase 4.2 tail-2). A role flag so the
    // molecules table doubles as the user reagent catalog: a user-saved reagent is
    // a molecules row with is_reagent=1 + its (mandatory) charge (the charge column
    // already exists). Existing rows default to 0 (not reagents), so the molecule
    // library and its screen are unchanged. Guarded ALTER, like v6/v7/v10/v11. ---
    if version < 12 {
        // Guard on the table existing (like v10/v11 guard on `jobs`): the migration
        // fixtures stub a DB at a version WITHOUT `molecules`, and migrate() runs every
        // remaining arm up to SCHEMA_VERSION. `column_exists` is Ok(false) for an absent
        // table (PRAGMA table_info returns empty), so this skips cleanly there.
        if column_exists(conn, "molecules", "id")?
            && !column_exists(conn, "molecules", "is_reagent")?
        {
            conn.execute_batch(
                "ALTER TABLE molecules ADD COLUMN is_reagent INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        version = 12;
    }

    // --- v12 -> v13: reaction/pathway data model (Phase 4.5 Stage C1, ADR-007
    // amended). Two grouping tables + a nullable jobs.pathway_id. Jobs are the work;
    // reactions/pathways are grouping metadata — deleting either NEVER deletes a job
    // (enforced in the Rust commands, which null pathway_id instead). Normalized: a
    // job carries pathway_id ONLY; its reaction is derived via `pathways` (no
    // reaction_id on jobs — deliberate deviation from ADR-007's both-FKs sketch, one
    // source of truth). Additive + idempotent: the CREATEs are IF NOT EXISTS, the
    // ALTER is column_exists-guarded (like v10/v11, on `jobs` existing). The
    // REFERENCES clauses document intent; app-level integrity lives in the commands. ---
    if version < 13 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS reactions (
                id          TEXT PRIMARY KEY,
                name        TEXT NOT NULL,
                description TEXT,
                created_at  TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE IF NOT EXISTS pathways (
                id          TEXT PRIMARY KEY,
                reaction_id TEXT NOT NULL REFERENCES reactions(id),
                label       TEXT NOT NULL,
                created_at  TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )?;
        if column_exists(conn, "jobs", "id")? && !column_exists(conn, "jobs", "pathway_id")? {
            // ADD COLUMN with a REFERENCES clause is permitted because the default is
            // NULL (SQLite's only FK-on-ALTER restriction). Nullable + additive: every
            // existing job stays a standalone job with pathway_id = NULL.
            conn.execute_batch(
                "ALTER TABLE jobs ADD COLUMN pathway_id TEXT REFERENCES pathways(id);",
            )?;
        }
        version = 13;
    }

    // --- v13 -> v14: reaction_reference_jobs (Phase 4.5 Stage C2b-2a, ADR-018). The
    // summed reactant reference for ABSOLUTE barriers: a reaction has 0+ references to
    // optimized-reactant jobs whose parsed final energies SUM to E(ref). A lean join
    // table mirroring the v13 reactions/pathways normalization — a reference row is
    // grouping metadata, NEVER a job (the same jobs-survive rule: delete_reaction removes
    // these rows in the commands, the referenced jobs stay standalone). The (reaction_id,
    // job_id) PK makes add_reference_job idempotent. Integrity (both ids must exist) is
    // enforced in the commands; the REFERENCES clauses document intent, as elsewhere.
    // Additive + idempotent: CREATE IF NOT EXISTS, no data touched. ---
    if version < 14 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS reaction_reference_jobs (
                reaction_id TEXT NOT NULL REFERENCES reactions(id),
                job_id      TEXT NOT NULL REFERENCES jobs(id),
                created_at  TEXT NOT NULL DEFAULT (datetime('now')),
                PRIMARY KEY (reaction_id, job_id)
            );",
        )?;
        version = 14;
    }

    // --- v14 -> v15: DFT re-opt fan-out linkage (Phase 4.5 Stage D unit D2a). Two nullable
    // FKs on `jobs` tagging a re-opt child back to its source: `source_ensemble_job_id` (the
    // GOAT ensemble job) + `source_conformer_index` (which conformer of that ensemble). NO new
    // table — the conformer set of a fan-out is DERIVED later by GROUP BY source_ensemble_job_id
    // (Fork 1), not stored. Nullable + additive: every existing job stays standalone with both
    // NULL. Jobs-survive (like v13/v14): deleting the source GOAT job nulls these in the commands,
    // never deletes the children. Guarded ALTER (column_exists on `jobs`, like v10/v11); the
    // REFERENCES clause documents intent (app-level integrity in the commands). ---
    if version < 15 {
        if column_exists(conn, "jobs", "id")?
            && !column_exists(conn, "jobs", "source_ensemble_job_id")?
        {
            // Nullable-default ADD COLUMN with a REFERENCES clause is permitted (SQLite's only
            // FK-on-ALTER restriction is a non-NULL default). Two separate ALTERs (SQLite adds
            // one column per statement).
            conn.execute_batch(
                "ALTER TABLE jobs ADD COLUMN source_ensemble_job_id TEXT REFERENCES jobs(id);
                 ALTER TABLE jobs ADD COLUMN source_conformer_index INTEGER;",
            )?;
        }
        version = 15;
    }

    // --- v15 -> v16: job groups (Phase 4.7.2, ADR-019). An adjacency-list tree of grouping
    // metadata (`groups`) plus a nullable `jobs.group_id`. Groups are NOT directories: a job
    // keeps its isolated `job_dir` (rule #3) wherever it sits in the tree; moving a job is a
    // one-row `UPDATE jobs.group_id` with ZERO filesystem ops (ADR-019 Decision 0). `parent_id`
    // is deliberately NOT `ON DELETE CASCADE` — deleting a group PROMOTES its children to the
    // deleted group's parent (Decision 3), done explicitly in `delete_group_conn`; a cascade would
    // destroy the subtree. `jobs.group_id … ON DELETE SET NULL` is the fallback (an orphaned job
    // drops to root) but the command re-parents jobs to the PARENT explicitly, so SET NULL only
    // fires if a group row is ever removed outside the command. Additive + idempotent. ---
    if version < 16 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS groups (
                id         TEXT PRIMARY KEY,
                name       TEXT NOT NULL,
                parent_id  TEXT REFERENCES groups(id),
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )?;
        if column_exists(conn, "jobs", "id")? && !column_exists(conn, "jobs", "group_id")? {
            // Nullable-default ADD COLUMN with a REFERENCES clause is permitted (SQLite's only
            // FK-on-ALTER restriction is a non-NULL default). `ON DELETE SET NULL` is legal here.
            conn.execute_batch(
                "ALTER TABLE jobs ADD COLUMN group_id TEXT REFERENCES groups(id) ON DELETE SET NULL;",
            )?;
        }
        version = 16;
    }

    // --- v16 -> v17: NEB two-file jobs (Phase 4.5 Stage E3a-1). A NEB-TS job needs a
    // SECOND file in its isolated dir — the product end image `product.xyz` the `%neb`
    // block references by relative path. `aux_files_json` is a nullable JSON object
    // {filename: content}, written at create time and MATERIALIZED into the job dir at
    // run (`prepare_job_dir`), so the "one dir, created at run" invariant (rule #3) is
    // unchanged — no pre-created draft dirs. Generic (any job type could carry aux
    // files); NULL for every existing/normal job. Additive + idempotent. ---
    if version < 17 {
        if column_exists(conn, "jobs", "id")? && !column_exists(conn, "jobs", "aux_files_json")? {
            conn.execute_batch("ALTER TABLE jobs ADD COLUMN aux_files_json TEXT;")?;
        }
        version = 17;
    }

    // --- v17 -> v18: server profiles for remote execution (Phase 5 unit 5.1, ADR-023). A
    // NEW `server_profiles` table (the flat `settings` k/v store cannot hold a multi-row
    // entity with typed per-profile columns) + a nullable `jobs.backend_id`. `backend_id` is
    // a nullable FK to `server_profiles(id)`, `NULL = local` backend — the v13 `pathway_id`
    // precedent EXACTLY: no `'local'` row, no backfill, every existing job stays local
    // (backend_id NULL). Verified specs (the connection-test measurement, rule #10) are
    // DISCRETE typed columns, never a JSON blob; a profile is a run target only once
    // `verified_at IS NOT NULL` (ADR-023). `core_mask` (rule #8 taskset) and the four
    // verified_* columns are nullable until measured. `ON DELETE SET NULL` is honoured on the
    // init_db connection (bundled `SQLITE_DEFAULT_FOREIGN_KEYS=1`), and `delete_server_profile`
    // ALSO nulls children explicitly (jobs-survive, like v13/v16) — a job never dies with its
    // profile. Additive + idempotent: CREATE IF NOT EXISTS, column_exists-guarded ALTER. ---
    if version < 18 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS server_profiles (
                id                 TEXT PRIMARY KEY,
                name               TEXT NOT NULL,
                host               TEXT NOT NULL,           -- ~/.ssh/config alias (ADR-005)
                remote_orca_path   TEXT NOT NULL,           -- absolute path (rule #1)
                remote_scratch_dir TEXT NOT NULL,           -- isolated job dirs live here (rule #3)
                core_mask          TEXT,                    -- taskset mask (rule #8), NULL until measured
                orca_version       TEXT,                    -- verified spec, NULL until connection-test
                openmpi_version    TEXT,                    -- rule #2, NULL until connection-test
                core_count         INTEGER,                 -- nproc ceiling, NULL until connection-test
                verified_at        TEXT,                    -- NULL = not verified = not a run target (ADR-023)
                created_at         TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )?;
        if column_exists(conn, "jobs", "id")? && !column_exists(conn, "jobs", "backend_id")? {
            // Nullable-default ADD COLUMN with a REFERENCES clause is permitted (SQLite's only
            // FK-on-ALTER restriction is a non-NULL default). `ON DELETE SET NULL` is legal.
            conn.execute_batch(
                "ALTER TABLE jobs ADD COLUMN backend_id TEXT \
                 REFERENCES server_profiles(id) ON DELETE SET NULL;",
            )?;
        }
        version = 18;
    }

    // --- v18 -> v19: the 5.1 Part B profile columns (ADR-024 n items 1 and 3). `slot_count`
    // is pinned to 1 by a CHECK: one profile has one `core_mask`, and parallel slots need one
    // disjoint mask each (Decision b) — they arrive with a later migration, together with the
    // measurement. Existing rows backfill to 1 through the DEFAULT. `availability_window` is a
    // nullable informational label (`HH:MM-HH:MM`, validated on write). Guarded on the table
    // existing (a fixture may stub a DB without it) and on each column being absent. ---
    if version < 19 {
        if column_exists(conn, "server_profiles", "id")? {
            if !column_exists(conn, "server_profiles", "slot_count")? {
                conn.execute_batch(
                    "ALTER TABLE server_profiles ADD COLUMN slot_count INTEGER NOT NULL \
                     DEFAULT 1 CHECK (slot_count = 1);",
                )?;
            }
            if !column_exists(conn, "server_profiles", "availability_window")? {
                conn.execute_batch(
                    "ALTER TABLE server_profiles ADD COLUMN availability_window TEXT;",
                )?;
            }
        }
        version = 19;
    }

    // --- v19 -> v20: a remote job's coordinates (ADR-024 o item 1, n 6b). Written once at
    // submit, before any ssh, and never rewritten from the profile: reconcile, cancel and fetch
    // use these, never the profile's current host/root. A job is remote iff they are non-NULL
    // (`Job::is_remote`), never by `backend_id`. The CHECK rides on the last column (an ADD
    // COLUMN may carry a CHECK naming earlier columns; SQLite tests it against existing rows,
    // which are all NULL here) and keeps the three all-NULL or all-set, so the local-only
    // filter `remote_host IS NULL` is exactly "has no coordinates". Guarded like v19. ---
    if version < 20 {
        if column_exists(conn, "jobs", "id")? {
            if !column_exists(conn, "jobs", "remote_host")? {
                conn.execute_batch("ALTER TABLE jobs ADD COLUMN remote_host TEXT;")?;
            }
            if !column_exists(conn, "jobs", "remote_job_dir")? {
                conn.execute_batch("ALTER TABLE jobs ADD COLUMN remote_job_dir TEXT;")?;
            }
            if !column_exists(conn, "jobs", "remote_socket")? {
                conn.execute_batch(
                    "ALTER TABLE jobs ADD COLUMN remote_socket TEXT CHECK ( \
                         (remote_host IS NULL) = (remote_job_dir IS NULL) \
                         AND (remote_host IS NULL) = (remote_socket IS NULL));",
                )?;
            }
        }
        version = 20;
    }

    // --- v20 -> v21: the pending cancel (ADR-024 o22.2). Each CHECK rides on its own new column
    // and may name earlier ones (the v20 form); SQLite tests an added CHECK against every existing
    // row, which here has both columns NULL and no `cancelling` status. The status CHECK names no
    // new column; it rides on the last one. Guarded like v19/v20, on `status` rather than `id`:
    // the CHECKs name it, and SQLite refuses an added CHECK over a missing column ("no such
    // column: status", measured on the stub fixtures' bare `jobs (id)`). A real `jobs` table has
    // had `status` since v2. ---
    if version < 21 {
        if column_exists(conn, "jobs", "status")? {
            if !column_exists(conn, "jobs", "cancel_requested_at")? {
                conn.execute_batch(
                    "ALTER TABLE jobs ADD COLUMN cancel_requested_at TEXT CHECK ( \
                         cancel_requested_at IS NULL \
                         OR (remote_host IS NOT NULL AND status IN ('queued', 'running', 'cancelling')));",
                )?;
            }
            if !column_exists(conn, "jobs", "cancel_sent_at")? {
                conn.execute_batch(
                    "ALTER TABLE jobs ADD COLUMN cancel_sent_at TEXT \
                         CHECK (cancel_sent_at IS NULL OR cancel_requested_at IS NOT NULL) \
                         CHECK (status <> 'cancelling' OR remote_host IS NOT NULL);",
                )?;
            }
        }
        version = 21;
    }

    // --- v21 -> v22: the pending submit (ADR-024 o23.5). The CHECK rides on the new column and
    // names earlier ones (the v20/v21 form); SQLite tests it against every existing row, which has
    // the column NULL. Guarded on `status` like v21 (the CHECK names it). ---
    if version < 22 {
        if column_exists(conn, "jobs", "status")? && !column_exists(conn, "jobs", "submit_pending_since")? {
            conn.execute_batch(
                "ALTER TABLE jobs ADD COLUMN submit_pending_since TEXT CHECK ( \
                     submit_pending_since IS NULL OR (remote_host IS NOT NULL AND status = 'queued'));",
            )?;
        }
        version = 22;
    }

    // --- v22 -> v23: the host facts of a server profile (ADR-024 o26.6). Three nullable columns
    // with no CHECK, so every existing row takes them as NULL. Guarded on the table (`id`) like the
    // v19 arm, then per column. ---
    if version < 23 {
        if column_exists(conn, "server_profiles", "id")? {
            for (col, ty) in [("mem_total_kib", "INTEGER"), ("disk_avail_bytes", "INTEGER"), ("host_facts_at", "TEXT")] {
                if !column_exists(conn, "server_profiles", col)? {
                    conn.execute_batch(&format!("ALTER TABLE server_profiles ADD COLUMN {col} {ty};"))?;
                }
            }
        }
        version = 23;
    }

    // --- v23 -> v24: the MCP orchestration server (ADR-027 decision 5). The grant table first, so
    // `jobs.grant_id` can reference it. Then the four `jobs` columns, guarded on `jobs.id` and per
    // column; each CHECK names only its own column and earlier new ones, so it is tested against
    // every existing row with `origin = 'user'` and the rest NULL. ---
    if version < 24 && target >= 24 {
        create_mcp_tables(conn)?;
        if column_exists(conn, "jobs", "id")? {
            let columns = [
                ("origin", "TEXT NOT NULL DEFAULT 'user' CHECK (origin IN ('user', 'mcp'))"),
                ("mcp_reasons", "TEXT"),
                ("grant_id", "TEXT REFERENCES mcp_grants(id) CHECK (grant_id IS NULL OR origin = 'mcp')"),
                (
                    "mcp_state",
                    "TEXT CHECK (mcp_state IS NULL OR (mcp_state = 'submitting' AND grant_id IS NOT NULL))",
                ),
            ];
            for (col, def) in columns {
                if !column_exists(conn, "jobs", col)? {
                    conn.execute_batch(&format!("ALTER TABLE jobs ADD COLUMN {col} {def};"))?;
                }
            }
        }
        version = 24;
    }

    // --- v24 -> v25: the target an MCP job was assembled for (ADR-027 M4c amendment, item 2). One
    // nullable column; its CHECK names only itself and the earlier `origin` (the v20 form), so SQLite
    // tests it against every existing row, which has it NULL. Guarded on `origin` (the CHECK names it:
    // a stub `jobs (id)` gains it in the v24 arm) and on the column itself, so a re-run is a no-op. No
    // FK: a deleted profile leaves the value, and `submit_job` refuses the run. ---
    if version < 25 && target >= 25 {
        if column_exists(conn, "jobs", "origin")? && !column_exists(conn, "jobs", "mcp_target")? {
            conn.execute_batch(
                "ALTER TABLE jobs ADD COLUMN mcp_target TEXT \
                     CHECK (mcp_target IS NULL OR (origin = 'mcp' AND mcp_target <> ''));",
            )?;
        }
        version = 25;
    }

    // --- v25 -> v26: molecules in the group tree (ADR-030 §5, unit U3). The v16 `jobs.group_id`
    // form on `molecules`: a nullable FK, `ON DELETE SET NULL` as the fallback only —
    // `delete_group_conn` promotes molecules to the parent explicitly. Guarded on the table (`id`,
    // the v12 form: a fixture may stub a DB without `molecules`) and on the column itself, so a
    // re-run is a no-op. Every existing row takes NULL (no project). ---
    if version < 26 && target >= 26 {
        if column_exists(conn, "molecules", "id")? && !column_exists(conn, "molecules", "group_id")? {
            conn.execute_batch(
                "ALTER TABLE molecules ADD COLUMN group_id TEXT REFERENCES groups(id) ON DELETE SET NULL;",
            )?;
        }
        version = 26;
    }

    // --- v26 -> v27: geometry lineage (ADR-031 §1, unit L2). Three nullable `jobs` columns in
    // order, each CHECK naming only its own column and the earlier new one (the v20 form), so SQLite
    // tests it against every existing row, which has all three NULL. The FK has no `ON DELETE`: the
    // one delete path nulls `source_job_id` (§6). Guarded on `jobs.id` and per column, so a re-run is
    // a no-op. No backfill here: that is the checked startup pass (§7, F5). ---
    if version < 27 && target >= 27 {
        if column_exists(conn, "jobs", "id")? {
            let columns = [
                ("source_ref", "TEXT"),
                (
                    "source_job_id",
                    "TEXT REFERENCES jobs(id) CHECK (source_job_id IS NULL OR source_ref IS NOT NULL)",
                ),
                (
                    "source_note",
                    "TEXT CHECK (source_note IS NULL OR \
                         (source_ref IS NULL AND length(CAST(source_note AS BLOB)) <= 500))",
                ),
            ];
            for (col, def) in columns {
                if !column_exists(conn, "jobs", col)? {
                    conn.execute_batch(&format!("ALTER TABLE jobs ADD COLUMN {col} {def};"))?;
                }
            }
            conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_jobs_source_job ON jobs(source_job_id);")?;
        }
        version = 27;
    }

    // --- v27 -> v28: real run times (ADR-024 o28, unit A10). Three nullable `jobs` columns in order;
    // the CHECK rides on the last and names the earlier two (the v20 form), so SQLite tests it against
    // every existing row, which has all three NULL (its first branch). `run_clock IS NOT NULL` is
    // spelled out: a CHECK passes on NULL, and `NULL IN (...)` is NULL, so without it a start (or a
    // pair) with no clock would pass (`run_times::tests::the_v28_check_refuses_every_illegal_pair`
    // measures o28 item 1's original text, corrected in the ADR, admitting it). Guarded on `jobs.id`
    // and per column, so a re-run is a no-op. It fills nothing: the pair is written only by
    // `run_times::record_run_times_conn` — at a terminal write, or by the checked backfill pass. ---
    if version < 28 && target >= 28 {
        if column_exists(conn, "jobs", "id")? {
            let columns = [
                ("run_started_at", "TEXT"),
                ("run_ended_at", "TEXT"),
                (
                    "run_clock",
                    "TEXT CHECK ((run_clock IS NULL AND run_started_at IS NULL AND run_ended_at IS NULL) \
                         OR (run_clock IS NOT NULL AND run_clock IN ('laptop', 'server') AND run_started_at IS NOT NULL \
                             AND (run_ended_at IS NULL OR run_ended_at >= run_started_at)))",
                ),
            ];
            for (col, def) in columns {
                if !column_exists(conn, "jobs", col)? {
                    conn.execute_batch(&format!("ALTER TABLE jobs ADD COLUMN {col} {def};"))?;
                }
            }
        }
        version = 28;
    }

    // --- v28 -> v29: one automatic retry of a job lost to a server restart (ADR-024 o29, unit A8).
    // Two `jobs` columns — the link (no FK: it outlives a deleted original) and the retry's own flag
    // (NOT NULL DEFAULT 0, so every existing row takes 0) — then the unique partial index that keeps
    // a job retried at most once, then the profile's switch (NOT NULL DEFAULT 1: every existing profile
    // keeps automatic retry on). Guarded on each table and per column, the index `IF NOT EXISTS`, so a
    // re-run is a no-op. It fills nothing: a retry row is written only by the poller's Lost
    // transaction (`poller::retry::create_retry_conn`). ---
    if version < 29 && target >= 29 {
        if column_exists(conn, "jobs", "id")? {
            let columns = [
                ("retry_of_job_id", "TEXT"),
                ("auto_retry", "INTEGER NOT NULL DEFAULT 0 CHECK (auto_retry IN (0, 1))"),
            ];
            for (col, def) in columns {
                if !column_exists(conn, "jobs", col)? {
                    conn.execute_batch(&format!("ALTER TABLE jobs ADD COLUMN {col} {def};"))?;
                }
            }
            conn.execute_batch(
                "CREATE UNIQUE INDEX IF NOT EXISTS jobs_one_retry ON jobs(retry_of_job_id) \
                     WHERE retry_of_job_id IS NOT NULL;",
            )?;
        }
        if column_exists(conn, "server_profiles", "id")? && !column_exists(conn, "server_profiles", "auto_retry_lost")? {
            conn.execute_batch(
                "ALTER TABLE server_profiles ADD COLUMN auto_retry_lost INTEGER NOT NULL DEFAULT 1 \
                     CHECK (auto_retry_lost IN (0, 1));",
            )?;
        }
        version = 29;
    }

    // --- v29 -> v30: stable SI codes (ADR-021 B12 amendment, item 2). A new table and its three
    // insert-only triggers, all `IF NOT EXISTS`, so a re-run is a no-op. It fills nothing: a row is
    // written only by the seed import and the SI export (`commands::si_codes`), and no existing row of
    // any table is read or changed here. ---
    if version < 30 && target >= 30 {
        conn.execute_batch(SI_CODES_V30_DDL)?;
        version = 30;
    }

    // Persist the resulting version so subsequent runs skip completed steps.
    conn.execute(
        "UPDATE settings SET value = ?1 WHERE key = 'schema_version'",
        rusqlite::params![version.to_string()],
    )?;
    debug_assert!(version >= target);
    Ok(())
}

/// Create the `results` table (schema v5). Factored out so tests can build just
/// this table on an in-memory DB. Narrow typed columns carry what the card shows
/// and the job list will sort by; `data_json` carries the full parsed structure
/// including per-atom arrays with their element order. Units are in the column
/// names (rule #11) — notably `t_times_s_eh` is **T·S in Eh**, not entropy S.
pub(crate) fn create_results_table(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS results (
            job_id              TEXT PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
            final_energy_eh     REAL,
            dipole_magnitude_au REAL,
            zpe_eh              REAL,
            inner_energy_u_eh   REAL,
            enthalpy_h_eh       REAL,
            t_times_s_eh        REAL,
            free_energy_g_eh    REAL,
            imaginary_count     INTEGER,
            homo_lumo_gap_eh    REAL,
            data_json           TEXT NOT NULL,
            parser_version      INTEGER NOT NULL,
            parsed_at           TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

/// Create the MCP tables (schema v24, ADR-027 decision 5): `mcp_grants` with its one-unrevoked
/// expression index, and `mcp_audit`. Times are `datetime('now')` text, **UTC on the laptop's
/// clock**; `expires_at` is compared as text, so every writer stores exactly that form
/// (`mcp::grant::check_utc_text`).
pub(crate) fn create_mcp_tables(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS mcp_grants (
            id            TEXT PRIMARY KEY,
            created_at    TEXT NOT NULL DEFAULT (datetime('now')),
            expires_at    TEXT NOT NULL,
            revoked_at    TEXT,
            targets       TEXT NOT NULL,   -- JSON array: \"local\" and/or server profile ids
            levels        TEXT NOT NULL,   -- JSON array of mcp::signature::MethodSignature
            max_jobs      INTEGER NOT NULL CHECK (max_jobs >= 1),
            max_in_flight INTEGER NOT NULL CHECK (max_in_flight >= 1),
            charged_jobs  INTEGER NOT NULL DEFAULT 0 CHECK (charged_jobs >= 0 AND charged_jobs <= max_jobs)
        );
        CREATE UNIQUE INDEX IF NOT EXISTS mcp_grants_one_unrevoked
            ON mcp_grants((revoked_at IS NULL)) WHERE revoked_at IS NULL;

        CREATE TABLE IF NOT EXISTS mcp_audit (
            id          INTEGER PRIMARY KEY,
            at          TEXT NOT NULL DEFAULT (datetime('now')),
            tool        TEXT NOT NULL,
            args        TEXT NOT NULL CHECK (length(args) <= {MCP_AUDIT_ARGS_MAX_CHARS}),
            disposition TEXT CHECK (disposition IS NULL OR disposition IN ('refused', 'proposed', 'submitted')),
            reasons     TEXT,              -- JSON array of mcp::steps::McpReason
            job_id      TEXT,              -- no FK: the audit outlives a deleted job
            grant_id    TEXT
        );"
    ))?;
    Ok(())
}

/// Create the manual-index tables (schema v9, ADR-013). Factored out so tests and
/// the ingest can build them on an in-memory DB.
///
/// `manual_sections` is the row-per-section store. The `anchor` is **nullable** and
/// paired with `anchor_source`: it is filled ONLY where the section's label was
/// cross-checked against `objects.inv` (1068 of 1586 on ORCA 6.1). For the rest the
/// correct HTML anchor is UNDETERMINED (rule #11) — `objects.inv` carries only
/// explicit labels, Sphinx auto-generates the others from the heading slug with
/// traversal-state suffixes we cannot recompute, and ~140 unlabelled sections
/// collide on that slug within a file. A guessed anchor points at a fragment that
/// does not exist and reads as "the manual moved", so we store NULL and let the
/// link land on the page. The synthetic `id` PK is deliberate: neither `anchor` nor
/// `(file, title_slug)` is unique (the collision above).
///
/// `manual_fts` is an **external-content** FTS5 over `manual_sections` — it stores
/// the search index but reads column values from the base table by `rowid=id`, so
/// the body text is not duplicated. Rebuilt wholesale on each ingest
/// (`INSERT INTO manual_fts(manual_fts) VALUES('rebuild')`). `bm25` is ASC
/// (less = more relevant — `fts5_is_available_with_ranking_and_snippet`).
pub(crate) fn create_manual_tables(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS manual_sections (
            id            INTEGER PRIMARY KEY,
            orca_version  TEXT NOT NULL,
            file          TEXT NOT NULL,
            level         INTEGER NOT NULL,
            title         TEXT NOT NULL,
            breadcrumb    TEXT NOT NULL,        -- JSON array of ancestor titles
            labels        TEXT NOT NULL,        -- JSON array of MyST labels
            anchor        TEXT,                 -- NULL when UNDETERMINED (rule #11)
            anchor_source TEXT NOT NULL,        -- 'objects_inv' | 'undetermined'
            body_md       TEXT NOT NULL,
            line_start    INTEGER NOT NULL,
            line_end      INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_manual_sections_version_file
            ON manual_sections(orca_version, file);

        CREATE VIRTUAL TABLE IF NOT EXISTS manual_fts USING fts5(
            title, breadcrumb, body_md,
            content='manual_sections', content_rowid='id',
            tokenize='porter unicode61'
        );

        CREATE TABLE IF NOT EXISTS manual_provenance (
            orca_version        TEXT PRIMARY KEY,
            base_url            TEXT,
            corpus_collected_at TEXT,
            corpus_hash         TEXT NOT NULL,
            sectioner_version   INTEGER NOT NULL,
            section_count       INTEGER NOT NULL,
            anchors_verified    INTEGER NOT NULL,
            indexed_at          TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

/// Whether `table` has a column named `col` (via `PRAGMA table_info`). Used to make
/// an additive `ALTER` idempotent across migration paths.
fn column_exists(conn: &Connection, table: &str, col: &str) -> Result<bool, AppError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let found = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .filter_map(|c| c.ok())
        .any(|name| name == col);
    Ok(found)
}

/// Read the stored `schema_version` from `settings`, defaulting to 1 for a
/// database seeded before versioning was tracked as an integer.
fn current_version(conn: &Connection) -> Result<i64, AppError> {
    let raw: String = conn.query_row(
        "SELECT value FROM settings WHERE key = 'schema_version'",
        [],
        |r| r.get(0),
    )?;
    Ok(raw.parse().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set only in the re-run of [`sqlite_datetime_now_is_utc_under_a_non_utc_tz`] under a non-UTC
    /// `TZ`: a `TZ` set inside a multi-threaded test process would race every other test.
    const UTC_PROBE_CHILD: &str = "ORCASTUDIO_UTC_PROBE_CHILD";

    /// **Rule #10 record for the app's own SQLite** (ADR-024 o22.14.6; rusqlite `bundled`, not the
    /// system 3.45.1 the `probe` log entry of 2026-10-18 measured): `datetime('now')` — every stored
    /// `created_at` / `started_at` / `completed_at` / `cancel_requested_at` / `cancel_sent_at` — is
    /// **UTC on the laptop's clock**, so the view converts it (`formatLaptopUtc`). The test re-runs
    /// itself with `TZ=Europe/Kyiv` (UTC+2/+3 all year), where the local clock really is off UTC
    /// (asserted first, so "≠ system UTC" can bite), and checks a fresh row's `created_at` default
    /// lies between two reads of the system clock in UTC. NEGATIVE CONTROL: read `datetime('now',
    /// 'localtime')` instead of `created_at` → red (3 h off here).
    #[test]
    fn sqlite_datetime_now_is_utc_under_a_non_utc_tz() {
        if std::env::var_os(UTC_PROBE_CHILD).is_some() {
            return utc_probe_under_kyiv();
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "db::tests::sqlite_datetime_now_is_utc_under_a_non_utc_tz", "--test-threads=1", "--nocapture"])
            .env(UTC_PROBE_CHILD, "1")
            .env("TZ", "Europe/Kyiv")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "the probe under TZ=Europe/Kyiv failed:\n{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("1 passed"), "the re-run ran the probe: {stdout}");
    }

    fn utc_probe_under_kyiv() {
        assert_eq!(std::env::var("TZ").as_deref(), Ok("Europe/Kyiv"));
        let dir = std::env::temp_dir().join(format!("orcastudio-utc-probe-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        let (local, utc, version): (String, String, String) = conn
            .query_row("SELECT datetime('now', 'localtime'), datetime('now'), sqlite_version()", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_ne!(local, utc, "TZ=Europe/Kyiv is in effect for SQLite (tzdata present), so a local time would differ");
        let before = system_utc();
        conn.execute("INSERT INTO jobs (id, title, input_content) VALUES ('probe', 't', '! HF')", []).unwrap();
        let created: String = conn.query_row("SELECT created_at FROM jobs WHERE id = 'probe'", [], |r| r.get(0)).unwrap();
        let after = system_utc();
        println!("[utc probe] SQLite {version}: system UTC {before} .. {after}; created_at {created}; SQLite local {local}");
        assert!(before <= created && created <= after, "created_at {created} is not system UTC ({before} .. {after})");
        drop(conn);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The system clock now in UTC as `YYYY-MM-DD HH:MM:SS`, computed here (days → civil date,
    /// H. Hinnant's algorithm), not by SQLite.
    fn system_utc() -> String {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
    }

    #[test]
    fn init_db_seeds_defaults() {
        let dir = std::env::temp_dir().join(format!("orcastudio-test-{}", std::process::id()));
        let conn = init_db(&dir).expect("init_db should succeed");

        let orca_path: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'orca_path'",
                [],
                |r| r.get(0),
            )
            .expect("orca_path should be seeded");
        assert_eq!(orca_path, "/opt/orca/orca");

        let version: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .expect("schema_version should be seeded");
        assert_eq!(version, SCHEMA_VERSION.to_string());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn migrate_v1_to_v2_preserves_settings() {
        // Simulate a Phase 0 (v1) database: settings only, a user-customised
        // orca_path, schema_version pinned at 1, and no jobs table.
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('orca_path', '/custom/orca');
             INSERT INTO settings (key, value) VALUES ('schema_version', '1');",
        )
        .expect("seed v1 schema");

        migrate(&conn).expect("v1 -> v2 migration should succeed");

        // Existing settings must be untouched.
        let orca_path: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'orca_path'",
                [],
                |r| r.get(0),
            )
            .expect("orca_path preserved");
        assert_eq!(orca_path, "/custom/orca");

        // Migration is forward-only to the current schema version.
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The jobs table now exists and is empty.
        let jobs: i64 = conn
            .query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0))
            .expect("jobs table should exist");
        assert_eq!(jobs, 0);
    }

    #[test]
    fn migrate_v2_to_v3_preserves_jobs() {
        // Simulate a Phase 1 (v2) database: settings + jobs table with one job,
        // schema_version pinned at 2, and no molecules table.
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('orca_path', '/opt/orca/orca');
             INSERT INTO settings (key, value) VALUES ('schema_version', '2');
             CREATE TABLE jobs (
                id            TEXT PRIMARY KEY,
                title         TEXT NOT NULL,
                input_content TEXT NOT NULL,
                status        TEXT NOT NULL DEFAULT 'draft',
                job_dir       TEXT,
                energy        REAL,
                wall_time     REAL,
                error_message TEXT,
                created_at    TEXT NOT NULL DEFAULT (datetime('now')),
                started_at    TEXT,
                completed_at  TEXT
             );
             INSERT INTO jobs (id, title, input_content) VALUES ('j1', 'water opt', '! r2SCAN-3c Opt');",
        )
        .expect("seed v2 schema");

        migrate(&conn).expect("v2 -> v3 migration should succeed");

        // migrate() always runs fully forward to the latest schema; the point of
        // this test is that the v2→v3 step (the molecules table) ran and left the
        // existing job untouched on the way.
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The existing job survived untouched.
        let title: String = conn
            .query_row("SELECT title FROM jobs WHERE id = 'j1'", [], |r| r.get(0))
            .expect("job preserved");
        assert_eq!(title, "water opt");

        // The molecules table now exists and is empty.
        let molecules: i64 = conn
            .query_row("SELECT COUNT(*) FROM molecules", [], |r| r.get(0))
            .expect("molecules table should exist");
        assert_eq!(molecules, 0);
    }

    #[test]
    fn migrate_v3_to_v4_preserves_jobs() {
        // Simulate a Phase 2.3 (v3) database: settings + jobs (without the
        // scene_json column) + molecules, schema_version pinned at 3, one job.
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('orca_path', '/opt/orca/orca');
             INSERT INTO settings (key, value) VALUES ('schema_version', '3');
             CREATE TABLE jobs (
                id            TEXT PRIMARY KEY,
                title         TEXT NOT NULL,
                input_content TEXT NOT NULL,
                status        TEXT NOT NULL DEFAULT 'draft',
                job_dir       TEXT,
                energy        REAL,
                wall_time     REAL,
                error_message TEXT,
                created_at    TEXT NOT NULL DEFAULT (datetime('now')),
                started_at    TEXT,
                completed_at  TEXT
             );
             CREATE TABLE molecules (id TEXT PRIMARY KEY, name TEXT NOT NULL, xyz TEXT NOT NULL);
             INSERT INTO jobs (id, title, input_content) VALUES ('j1', 'water opt', '! r2SCAN-3c Opt');",
        )
        .expect("seed v3 schema");

        migrate(&conn).expect("v3 -> v4 migration should succeed");

        // Migrated fully forward; the v3→v4 step added the scene_json column.
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The pre-existing job survived untouched, and its new scene_json is NULL
        // (a job created before v4 carries no snapshot — not an anomaly).
        let (title, scene_json): (String, Option<String>) = conn
            .query_row(
                "SELECT title, scene_json FROM jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("job preserved with a scene_json column");
        assert_eq!(title, "water opt");
        assert_eq!(scene_json, None);
    }

    #[test]
    fn migrate_v4_to_v5_adds_results_and_preserves_jobs() {
        // A Phase 2.5 (v4) database: jobs (with scene_json) + a completed job, no
        // results table.
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '4');
             CREATE TABLE jobs (
                id TEXT PRIMARY KEY, title TEXT NOT NULL, input_content TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'draft', job_dir TEXT, energy REAL,
                wall_time REAL, error_message TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                started_at TEXT, completed_at TEXT, scene_json TEXT
             );
             INSERT INTO jobs (id, title, input_content, status)
                VALUES ('j1', 'ethane', '! r2SCAN-3c Opt Freq', 'completed');",
        )
        .expect("seed v4 schema");

        migrate(&conn).expect("v4 -> v5 migration should succeed");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // Existing completed job untouched.
        let status: String = conn
            .query_row("SELECT status FROM jobs WHERE id = 'j1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "completed");

        // The results table now exists and is empty.
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM results", [], |r| r.get(0))
            .expect("results table should exist");
        assert_eq!(n, 0);
    }

    #[test]
    fn migrate_v5_to_v6_adds_imaginary_count_via_guarded_alter() {
        // A DB stopped at v5: a results table WITHOUT imaginary_count.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '5');
             CREATE TABLE jobs (id TEXT PRIMARY KEY);
             CREATE TABLE results (
                job_id TEXT PRIMARY KEY, final_energy_eh REAL, dipole_magnitude_au REAL,
                zpe_eh REAL, inner_energy_u_eh REAL, enthalpy_h_eh REAL, t_times_s_eh REAL,
                free_energy_g_eh REAL, data_json TEXT NOT NULL, parser_version INTEGER NOT NULL,
                parsed_at TEXT NOT NULL DEFAULT (datetime('now'))
             );",
        )
        .unwrap();
        assert!(!column_exists(&conn, "results", "imaginary_count").unwrap());

        migrate(&conn).expect("v5 -> v6 should add the column");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert!(column_exists(&conn, "results", "imaginary_count").unwrap());
        // migrate() runs fully forward, so v7's column is present too.
        assert!(column_exists(&conn, "results", "homo_lumo_gap_eh").unwrap());
    }

    #[test]
    fn migrate_v6_to_v7_adds_homo_lumo_gap() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '6');
             CREATE TABLE jobs (id TEXT PRIMARY KEY);
             CREATE TABLE results (
                job_id TEXT PRIMARY KEY, final_energy_eh REAL, dipole_magnitude_au REAL,
                zpe_eh REAL, inner_energy_u_eh REAL, enthalpy_h_eh REAL, t_times_s_eh REAL,
                free_energy_g_eh REAL, imaginary_count INTEGER, data_json TEXT NOT NULL,
                parser_version INTEGER NOT NULL, parsed_at TEXT NOT NULL DEFAULT (datetime('now'))
             );",
        )
        .unwrap();
        assert!(!column_exists(&conn, "results", "homo_lumo_gap_eh").unwrap());
        migrate(&conn).expect("v6 -> v7");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert!(column_exists(&conn, "results", "homo_lumo_gap_eh").unwrap());
    }

    #[test]
    fn migrate_v7_to_v8_backfills_energy_from_results() {
        // A pre-v8 DB: two completed jobs both parsed (results present), but only
        // ONE has jobs.energy filled — the other is NULL (the output.out tail
        // missed the far-back final energy; unit 3.9 defect 2). A third job has a
        // NULL energy and NO results row (never parsed) → must stay NULL.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '7');
             CREATE TABLE jobs (id TEXT PRIMARY KEY, energy REAL, wall_time REAL);
             INSERT INTO jobs (id, energy) VALUES ('big', NULL);
             INSERT INTO jobs (id, energy) VALUES ('small', -76.4);
             INSERT INTO jobs (id, energy) VALUES ('unparsed', NULL);
             CREATE TABLE results (
                job_id TEXT PRIMARY KEY, final_energy_eh REAL, dipole_magnitude_au REAL,
                zpe_eh REAL, inner_energy_u_eh REAL, enthalpy_h_eh REAL, t_times_s_eh REAL,
                free_energy_g_eh REAL, imaginary_count INTEGER, homo_lumo_gap_eh REAL,
                data_json TEXT NOT NULL, parser_version INTEGER NOT NULL,
                parsed_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             INSERT INTO results (job_id, final_energy_eh, data_json, parser_version)
                VALUES ('big', -843.690396, '{}', 3);
             INSERT INTO results (job_id, final_energy_eh, data_json, parser_version)
                VALUES ('small', -76.418939, '{}', 3);",
        )
        .unwrap();

        migrate(&conn).expect("v7 -> v8");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        let energy = |id: &str| -> Option<f64> {
            conn.query_row("SELECT energy FROM jobs WHERE id = ?1", [id], |r| {
                r.get::<_, Option<f64>>(0)
            })
            .unwrap()
        };
        // The NULL-energy parsed job is backfilled from results.
        assert_eq!(energy("big"), Some(-843.690396));
        // A job that already had an energy is untouched (not clobbered).
        assert_eq!(energy("small"), Some(-76.4));
        // A job with no results row stays NULL.
        assert_eq!(energy("unparsed"), None);
    }

    #[test]
    fn migrate_v8_to_v9_adds_manual_tables_and_preserves_data() {
        // A v8 DB: settings + jobs with one job. The v9 step adds the manual tables.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '8');
             CREATE TABLE jobs (id TEXT PRIMARY KEY, energy REAL);
             INSERT INTO jobs (id, energy) VALUES ('j1', -76.4);",
        )
        .unwrap();

        migrate(&conn).expect("v8 -> v9");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The pre-existing job is untouched.
        let e: Option<f64> = conn
            .query_row("SELECT energy FROM jobs WHERE id = 'j1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(e, Some(-76.4));

        // The manual tables now exist and are empty; the external-content FTS works.
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM manual_sections", [], |r| r.get(0))
            .expect("manual_sections exists");
        assert_eq!(n, 0);
        conn.execute_batch(
            "INSERT INTO manual_sections
                (id, orca_version, file, level, title, breadcrumb, labels, anchor,
                 anchor_source, body_md, line_start, line_end)
             VALUES (1, '6.1', 'contents/x', 2, 'RIJCOSX', '[]', '[]', 'sec-x',
                 'objects_inv', 'the RIJCOSX approximation', 0, 3);
             INSERT INTO manual_fts(manual_fts) VALUES('rebuild');",
        )
        .expect("insert + rebuild external-content FTS");
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM manual_fts WHERE manual_fts MATCH 'rijcosx'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "FTS indexes the base table's body_md");
        // A NULL anchor is allowed (UNDETERMINED, rule #11).
        conn.execute_batch(
            "INSERT INTO manual_sections
                (id, orca_version, file, level, title, breadcrumb, labels, anchor,
                 anchor_source, body_md, line_start, line_end)
             VALUES (2, '6.1', 'contents/y', 2, 'Keywords', '[]', '[]', NULL,
                 'undetermined', 'body', 0, 1);",
        )
        .expect("NULL anchor is permitted");
    }

    #[test]
    fn migrate_v9_to_v10_adds_index_map_json_and_preserves_jobs() {
        // A v9 DB with one job carrying input_content. The v10 step adds the nullable
        // index_map_json column; the pre-existing job is untouched and its new column
        // is NULL (unit 1d: every row NULL, the parser derives an identity map).
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '9');
             CREATE TABLE jobs (id TEXT PRIMARY KEY, input_content TEXT NOT NULL);
             INSERT INTO jobs (id, input_content) VALUES ('j1', '* xyz 0 1');",
        )
        .unwrap();
        assert!(!column_exists(&conn, "jobs", "index_map_json").unwrap());

        migrate(&conn).expect("v9 -> v10");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert!(column_exists(&conn, "jobs", "index_map_json").unwrap());

        // Pre-existing job preserved; the new column is NULL for it.
        let (input, map): (String, Option<String>) = conn
            .query_row(
                "SELECT input_content, index_map_json FROM jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(input, "* xyz 0 1");
        assert_eq!(map, None, "unit 1d: every row is NULL (minting is unit 1e)");
    }

    #[test]
    fn migrate_v10_to_v11_adds_scene_log_json_and_preserves_jobs() {
        // A v10 DB with one job. The v11 step adds the nullable scene_log_json column
        // (unit 2b); the pre-existing job is untouched and its new column is NULL (a
        // legacy job seeds a fresh log on New iteration).
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '10');
             CREATE TABLE jobs (id TEXT PRIMARY KEY, input_content TEXT NOT NULL);
             INSERT INTO jobs (id, input_content) VALUES ('j1', '* xyz 0 1');",
        )
        .unwrap();
        assert!(!column_exists(&conn, "jobs", "scene_log_json").unwrap());

        migrate(&conn).expect("v10 -> v11");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert!(column_exists(&conn, "jobs", "scene_log_json").unwrap());

        let (input, log): (String, Option<String>) = conn
            .query_row(
                "SELECT input_content, scene_log_json FROM jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(input, "* xyz 0 1");
        assert_eq!(log, None, "legacy job: NULL log (seeds fresh on New iteration)");
    }

    #[test]
    fn migrate_v12_to_v13_adds_reaction_tables_and_preserves_data() {
        // A v12 DB: settings + jobs (one populated job) + molecules (one row). The
        // v13 step adds `reactions`/`pathways` and a nullable `jobs.pathway_id`; the
        // pre-existing data is untouched and the new column is NULL for the old job
        // (invariant 3: pathway_id = NULL is the normal state for every existing job).
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '12');
             CREATE TABLE jobs (
                id TEXT PRIMARY KEY, title TEXT NOT NULL, input_content TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'draft', energy REAL,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             INSERT INTO jobs (id, title, input_content, status, energy)
                VALUES ('j1', 'ethane scan', '! r2SCAN-3c Opt', 'completed', -79.8);
             CREATE TABLE molecules (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, xyz TEXT NOT NULL,
                is_reagent INTEGER NOT NULL DEFAULT 0
             );
             INSERT INTO molecules (id, name, xyz) VALUES ('m1', 'ethane', '* xyz 0 1');",
        )
        .unwrap();
        assert!(!column_exists(&conn, "jobs", "pathway_id").unwrap());

        migrate(&conn).expect("v12 -> v13");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The two grouping tables now exist and are empty.
        let reactions: i64 = conn
            .query_row("SELECT COUNT(*) FROM reactions", [], |r| r.get(0))
            .expect("reactions table should exist");
        assert_eq!(reactions, 0);
        let pathways: i64 = conn
            .query_row("SELECT COUNT(*) FROM pathways", [], |r| r.get(0))
            .expect("pathways table should exist");
        assert_eq!(pathways, 0);

        // jobs.pathway_id exists and is NULL for the pre-existing job; the rest of the
        // job is intact.
        assert!(column_exists(&conn, "jobs", "pathway_id").unwrap());
        let (title, energy, pathway_id): (String, Option<f64>, Option<String>) = conn
            .query_row(
                "SELECT title, energy, pathway_id FROM jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .expect("job preserved with a pathway_id column");
        assert_eq!(title, "ethane scan");
        assert_eq!(energy, Some(-79.8));
        assert_eq!(pathway_id, None, "every existing job is standalone (pathway_id NULL)");

        // The molecule row is intact.
        let mol_name: String = conn
            .query_row("SELECT name FROM molecules WHERE id = 'm1'", [], |r| r.get(0))
            .expect("molecule preserved");
        assert_eq!(mol_name, "ethane");
    }

    #[test]
    fn migrate_v13_to_v14_adds_reference_jobs_and_preserves_data() {
        // A v13 DB: settings + jobs (one job) + reactions + pathways (one each) with a
        // job attached to the pathway. The v14 step adds `reaction_reference_jobs`; all
        // pre-existing data (jobs, reactions, pathways, the pathway_id grouping) is
        // untouched (C-migrate-preserves).
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '13');
             CREATE TABLE jobs (
                id TEXT PRIMARY KEY, title TEXT NOT NULL, input_content TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'draft', energy REAL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')), pathway_id TEXT
             );
             CREATE TABLE reactions (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             CREATE TABLE pathways (
                id TEXT PRIMARY KEY, reaction_id TEXT NOT NULL, label TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             INSERT INTO reactions (id, name) VALUES ('r1', 'NaBH4 reduction');
             INSERT INTO pathways (id, reaction_id, label) VALUES ('p1', 'r1', 'si-face');
             INSERT INTO jobs (id, title, input_content, status, energy, pathway_id)
                VALUES ('j1', 'si scan', '! r2SCAN-3c Opt', 'completed', -79.8, 'p1');",
        )
        .unwrap();
        assert!(!column_exists(&conn, "reaction_reference_jobs", "job_id").unwrap());

        migrate(&conn).expect("v13 -> v14");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The new join table now exists and is empty.
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM reaction_reference_jobs", [], |r| r.get(0))
            .expect("reaction_reference_jobs table should exist");
        assert_eq!(n, 0);

        // All pre-existing data is intact — reaction, pathway, and the attached job with
        // its grouping FK preserved.
        let rname: String = conn
            .query_row("SELECT name FROM reactions WHERE id = 'r1'", [], |r| r.get(0))
            .expect("reaction preserved");
        assert_eq!(rname, "NaBH4 reduction");
        let (title, energy, pathway_id): (String, Option<f64>, Option<String>) = conn
            .query_row(
                "SELECT title, energy, pathway_id FROM jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .expect("job preserved");
        assert_eq!(title, "si scan");
        assert_eq!(energy, Some(-79.8));
        assert_eq!(pathway_id.as_deref(), Some("p1"), "the grouping FK is untouched");

        // Idempotent: a second migrate() is a no-op.
        migrate(&conn).expect("v14 -> v14 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn migrate_v14_to_v15_adds_source_fks_and_preserves_jobs() {
        // A v14 DB: settings + jobs (one job). The v15 step adds the two nullable re-opt
        // linkage columns; the pre-existing job is untouched and both new columns are NULL
        // on it (every old job is standalone — not a re-opt child).
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '14');
             CREATE TABLE jobs (
                id TEXT PRIMARY KEY, title TEXT NOT NULL, input_content TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'draft', energy REAL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')), pathway_id TEXT
             );
             INSERT INTO jobs (id, title, input_content, status, energy)
                VALUES ('g1', 'Conformer search — butane', '! XTB GOAT', 'completed', -13.66);",
        )
        .unwrap();
        assert!(!column_exists(&conn, "jobs", "source_ensemble_job_id").unwrap());
        assert!(!column_exists(&conn, "jobs", "source_conformer_index").unwrap());

        migrate(&conn).expect("v14 -> v15");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The two columns now exist and are NULL on the pre-existing job.
        let (title, energy, src_job, src_idx): (String, Option<f64>, Option<String>, Option<i64>) =
            conn.query_row(
                "SELECT title, energy, source_ensemble_job_id, source_conformer_index
                 FROM jobs WHERE id = 'g1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .expect("job preserved with the two new columns");
        assert_eq!(title, "Conformer search — butane");
        assert_eq!(energy, Some(-13.66));
        assert_eq!(src_job, None, "an existing job is not a re-opt child (link NULL)");
        assert_eq!(src_idx, None, "an existing job has no source conformer index");

        // A child can carry both FKs (the shape D2a writes).
        conn.execute_batch(
            "INSERT INTO jobs (id, title, input_content, status, source_ensemble_job_id, source_conformer_index)
             VALUES ('c1', 're-opt #0 — Conformer search — butane', '! r2SCAN-3c Opt Freq', 'queued', 'g1', 0);",
        )
        .unwrap();
        let (src_job, src_idx): (Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT source_ensemble_job_id, source_conformer_index FROM jobs WHERE id = 'c1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(src_job.as_deref(), Some("g1"));
        assert_eq!(src_idx, Some(0));

        // Idempotent: a second migrate() is a no-op.
        migrate(&conn).expect("v15 -> v15 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn migrate_v15_to_v16_adds_groups_table_and_group_id_and_preserves_jobs() {
        // A v15 DB: settings + jobs (one job). The v16 step adds the `groups` table and a
        // nullable `jobs.group_id`; the pre-existing job is untouched and `group_id` is NULL
        // on it (every old job is ungrouped).
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '15');
             CREATE TABLE jobs (
                id TEXT PRIMARY KEY, title TEXT NOT NULL, input_content TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'draft', energy REAL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')), pathway_id TEXT
             );
             INSERT INTO jobs (id, title, input_content, status, energy)
                VALUES ('j1', 'water opt', '! r2SCAN-3c Opt', 'completed', -76.42);",
        )
        .unwrap();
        assert!(!column_exists(&conn, "jobs", "group_id").unwrap());

        migrate(&conn).expect("v15 -> v16");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The `groups` table exists and `jobs.group_id` is NULL on the pre-existing job.
        assert!(column_exists(&conn, "groups", "id").unwrap());
        assert!(column_exists(&conn, "jobs", "group_id").unwrap());
        let (title, energy, group_id): (String, Option<f64>, Option<String>) = conn
            .query_row(
                "SELECT title, energy, group_id FROM jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .expect("job preserved with a group_id column");
        assert_eq!(title, "water opt");
        assert_eq!(energy, Some(-76.42));
        assert_eq!(group_id, None, "every existing job is ungrouped (group_id NULL)");

        // A group with a self-referential parent chain is representable (adjacency list).
        conn.execute_batch(
            "INSERT INTO groups (id, name, parent_id) VALUES ('r', 'root study', NULL);
             INSERT INTO groups (id, name, parent_id) VALUES ('s', 'sub', 'r');
             UPDATE jobs SET group_id = 's' WHERE id = 'j1';",
        )
        .unwrap();
        let (parent, gid): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT g.parent_id, j.group_id FROM groups g, jobs j WHERE g.id = 's' AND j.id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(parent.as_deref(), Some("r"));
        assert_eq!(gid.as_deref(), Some("s"));

        // Idempotent: a second migrate() is a no-op.
        migrate(&conn).expect("v16 -> v16 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn migrate_v17_to_v18_adds_server_profiles_and_backend_id_and_preserves_jobs() {
        // A v17 DB with `PRAGMA foreign_keys = ON` (mirroring the init_db connection, where
        // the bundled SQLite enforces FKs). The v18 step adds the `server_profiles` table and
        // a nullable `jobs.backend_id`; the pre-existing job is untouched and `backend_id` is
        // NULL on it (every old job is local — the NULL = local decision, ADR-023).
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '17');
             CREATE TABLE jobs (
                id TEXT PRIMARY KEY, title TEXT NOT NULL, input_content TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'draft', energy REAL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')), pathway_id TEXT
             );
             INSERT INTO jobs (id, title, input_content, status, energy)
                VALUES ('j1', 'water opt', '! r2SCAN-3c Opt', 'completed', -76.42);",
        )
        .unwrap();
        assert!(!column_exists(&conn, "jobs", "backend_id").unwrap());

        migrate(&conn).expect("v17 -> v18");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The `server_profiles` table exists and `jobs.backend_id` is NULL on the old job.
        assert!(column_exists(&conn, "server_profiles", "id").unwrap());
        assert!(column_exists(&conn, "jobs", "backend_id").unwrap());
        let (title, energy, backend_id): (String, Option<f64>, Option<String>) = conn
            .query_row(
                "SELECT title, energy, backend_id FROM jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .expect("job preserved with a backend_id column");
        assert_eq!(title, "water opt");
        assert_eq!(energy, Some(-76.42));
        assert_eq!(
            backend_id, None,
            "every existing job stays local (backend_id NULL, no 'local' row) — ADR-023"
        );

        // NEGATIVE CONTROL (bites): backend_id must be a NULLABLE column added WITHOUT a
        // non-null default. Inserting a job that names NO backend must succeed and leave
        // backend_id NULL. If the migration had added the column `NOT NULL DEFAULT '...'`
        // (a backfill to a phantom 'local' row), this INSERT-without-backend would either
        // fail or the read below would be Some(...), and the assert flips red.
        conn.execute(
            "INSERT INTO jobs (id, title, input_content, status) \
             VALUES ('j2', 'no backend', '! SP', 'draft')",
            [],
        )
        .expect("a job with no backend_id must be insertable (column is nullable)");
        let b2: Option<String> = conn
            .query_row("SELECT backend_id FROM jobs WHERE id = 'j2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(b2, None, "a fresh job defaults to local, not a phantom 'local' profile");

        // A profile row is representable and the discrete verified_* columns hold typed specs;
        // an UNVERIFIED profile carries NULL verified_at (not a run target).
        conn.execute_batch(
            "INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir)
                VALUES ('p1', 'uni cluster', 'uni', '/opt/orca/orca', '/scratch/anton');
             UPDATE jobs SET backend_id = 'p1' WHERE id = 'j1';",
        )
        .unwrap();
        let verified_at: Option<String> = conn
            .query_row(
                "SELECT verified_at FROM server_profiles WHERE id = 'p1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(verified_at, None, "a profile is unverified (not a run target) until stamped");

        // ON DELETE SET NULL fires on this FK-enforcing connection: deleting the profile
        // NULLS the child job's backend_id (the job survives, dropping back to local).
        conn.execute("DELETE FROM server_profiles WHERE id = 'p1'", [])
            .expect("delete profile");
        assert!(job_still_exists(&conn, "j1"), "the job MUST survive its profile's deletion");
        let after: Option<String> = conn
            .query_row("SELECT backend_id FROM jobs WHERE id = 'j1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(after, None, "ON DELETE SET NULL nulled backend_id — the job is local again");

        // Idempotent: a second migrate() is a no-op.
        migrate(&conn).expect("v18 -> v18 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// A v18 database exactly as the v18 arm creates it, holding one existing profile row.
    fn v18_db_with_a_profile() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '18');
             CREATE TABLE server_profiles (
                id                 TEXT PRIMARY KEY,
                name               TEXT NOT NULL,
                host               TEXT NOT NULL,
                remote_orca_path   TEXT NOT NULL,
                remote_scratch_dir TEXT NOT NULL,
                core_mask          TEXT,
                orca_version       TEXT,
                openmpi_version    TEXT,
                core_count         INTEGER,
                verified_at        TEXT,
                created_at         TEXT NOT NULL DEFAULT (datetime('now'))
             );
             INSERT INTO server_profiles
                (id, name, host, remote_orca_path, remote_scratch_dir, core_mask,
                 orca_version, openmpi_version, core_count, verified_at)
                VALUES ('p1', 'uni', 'uni', '/opt/orca/orca', '/home/anton/.orcastudio', '0-23',
                        '6.1.1', '4.1.6', 48, '2026-10-03 10:00:00');",
        )
        .unwrap();
        conn
    }

    #[test]
    fn migrate_v18_to_v19_backfills_slot_count_and_keeps_the_row() {
        let conn = v18_db_with_a_profile();
        migrate(&conn).expect("v18 -> v19");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        let (slot_count, window, host, verified_at): (i64, Option<String>, String, Option<String>) = conn
            .query_row(
                "SELECT slot_count, availability_window, host, verified_at
                 FROM server_profiles WHERE id = 'p1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(slot_count, 1, "an existing profile backfills to one slot");
        assert_eq!(window, None, "no window unless the user sets one");
        assert_eq!(host, "uni");
        assert_eq!(verified_at.as_deref(), Some("2026-10-03 10:00:00"), "the migration changes no stamp");

        // Idempotent: a second migrate() is a no-op.
        migrate(&conn).expect("v19 -> v19 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    // NEGATIVE CONTROL (bites): the CHECK is what keeps a second slot out until per-slot masks
    // exist (ADR-024 n item 1). A migration without it lets 2 and 0 through and these go red.
    #[test]
    fn migrate_v19_slot_count_check_rejects_anything_but_one() {
        let conn = v18_db_with_a_profile();
        migrate(&conn).expect("v18 -> v19");
        for bad in [2, 0, -1] {
            let err = conn.execute(
                "UPDATE server_profiles SET slot_count = ?1 WHERE id = 'p1'",
                rusqlite::params![bad],
            );
            assert!(err.is_err(), "slot_count = {bad} must be rejected by the CHECK");
            let err = conn.execute(
                "INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir, slot_count)
                 VALUES ('p2', 'x', 'x', '/o', '/r', ?1)",
                rusqlite::params![bad],
            );
            assert!(err.is_err(), "inserting slot_count = {bad} must be rejected by the CHECK");
        }
        conn.execute("UPDATE server_profiles SET slot_count = 1 WHERE id = 'p1'", [])
            .expect("1 is the one allowed value");
    }

    #[test]
    fn fresh_db_has_the_v19_columns_with_their_defaults() {
        let dir = std::env::temp_dir().join(format!("orcastudio-test-v19-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        assert!(column_exists(&conn, "server_profiles", "slot_count").unwrap());
        assert!(column_exists(&conn, "server_profiles", "availability_window").unwrap());
        conn.execute(
            "INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir)
             VALUES ('p1', 'x', 'x', '/o', '/r')",
            [],
        )
        .unwrap();
        let slot_count: i64 = conn
            .query_row("SELECT slot_count FROM server_profiles WHERE id = 'p1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(slot_count, 1);
        assert!(conn
            .execute("UPDATE server_profiles SET slot_count = 2 WHERE id = 'p1'", [])
            .is_err());
        drop(conn);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A v19 database holding one local job and one profile — the jobs columns as a real v19
    /// database has them (every arm up to v19 applied by `migrate` itself).
    fn v19_db_with_a_job() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '1');",
        )
        .unwrap();
        // Bring a fresh DB to v19 by running the real arms, then pin the version back so the
        // v20 arm is what runs next.
        migrate(&conn).unwrap();
        conn.execute_batch(
            "UPDATE settings SET value = '19' WHERE key = 'schema_version';",
        )
        .unwrap();
        // The v22 and v21 columns first: their CHECKs name `remote_host`, and SQLite refuses to drop
        // a column another column's CHECK names.
        for col in ["submit_pending_since", "cancel_sent_at", "cancel_requested_at", "remote_socket", "remote_job_dir", "remote_host"] {
            conn.execute_batch(&format!("ALTER TABLE jobs DROP COLUMN {col};")).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO jobs (id, title, input_content, status, energy)
                VALUES ('j1', 'water opt', '! r2SCAN-3c Opt', 'running', -76.42);",
        )
        .unwrap();
        assert!(!column_exists(&conn, "jobs", "remote_host").unwrap());
        conn
    }

    #[test]
    fn migrate_v19_to_v20_adds_null_coordinates_and_keeps_the_job() {
        let conn = v19_db_with_a_job();
        migrate(&conn).expect("v19 -> v20");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        let (title, status, host, dir, socket): (String, String, Option<String>, Option<String>, Option<String>) =
            conn.query_row(
                "SELECT title, status, remote_host, remote_job_dir, remote_socket FROM jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!((title.as_str(), status.as_str()), ("water opt", "running"));
        assert_eq!((host, dir, socket), (None, None, None), "an existing job stays local");

        migrate(&conn).expect("v20 -> v20 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    // NEGATIVE CONTROL (bites): the CHECK is what makes `remote_host IS NULL` mean "no
    // coordinates". Without it a half-written row (host set, dir NULL) would pass the local-only
    // filter one way and `Job::is_remote` another; these inserts go through and the test is red.
    #[test]
    fn migrate_v20_check_rejects_partial_coordinates() {
        let conn = v19_db_with_a_job();
        migrate(&conn).expect("v19 -> v20");
        let insert = |id: &str, host: Option<&str>, dir: Option<&str>, sock: Option<&str>| {
            conn.execute(
                "INSERT INTO jobs (id, title, input_content, status, remote_host, remote_job_dir, remote_socket)
                 VALUES (?1, 't', '! SP', 'queued', ?2, ?3, ?4)",
                rusqlite::params![id, host, dir, sock],
            )
        };
        let (h, d, s) = (Some("uni"), Some("/r/jobs/x"), Some("/r/tsp/slot0.sock"));
        for (id, host, dir, sock) in [
            ("p1", h, None, None),
            ("p2", None, d, None),
            ("p3", None, None, s),
            ("p4", h, d, None),
            ("p5", h, None, s),
            ("p6", None, d, s),
        ] {
            assert!(insert(id, host, dir, sock).is_err(), "{id}: partial coordinates must be rejected");
        }
        insert("full", h, d, s).expect("all three set is a remote job");
        insert("none", None, None, None).expect("all three NULL is a local job");
        assert!(
            conn.execute("UPDATE jobs SET remote_socket = NULL WHERE id = 'full'", []).is_err(),
            "an UPDATE that leaves a partial row is rejected too"
        );
    }

    /// A v20 database holding local and remote jobs in every state a v20 row can be in — the jobs
    /// columns as a real v20 database has them (every arm up to v20 applied by `migrate` itself).
    fn v20_db_with_jobs() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '1');",
        )
        .unwrap();
        migrate(&conn).unwrap();
        conn.execute_batch(
            "UPDATE settings SET value = '20' WHERE key = 'schema_version';
             ALTER TABLE jobs DROP COLUMN submit_pending_since;
             ALTER TABLE jobs DROP COLUMN cancel_sent_at;
             ALTER TABLE jobs DROP COLUMN cancel_requested_at;",
        )
        .unwrap();
        for (id, status, remote) in [
            ("l-draft", "draft", false),
            ("l-queued", "queued", false),
            ("l-running", "running", false),
            ("l-parsed", "parsed", false),
            ("l-cancelled", "cancelled", false),
            ("r-queued", "queued", true),
            ("r-running", "running", true),
            ("r-completed", "completed", true),
            ("r-failed", "failed", true),
            ("r-cancelled", "cancelled", true),
        ] {
            insert_job_row(&conn, id, status, remote).unwrap();
        }
        assert!(!column_exists(&conn, "jobs", "cancel_requested_at").unwrap());
        conn
    }

    /// One job row; a remote one with all three coordinates.
    fn insert_job_row(conn: &Connection, id: &str, status: &str, remote: bool) -> rusqlite::Result<usize> {
        let (host, dir, sock) = if remote {
            (Some("uni"), Some(format!("/r/jobs/{id}")), Some("/r/tsp/slot0.sock"))
        } else {
            (None, None, None)
        };
        conn.execute(
            "INSERT INTO jobs (id, title, input_content, status, remote_host, remote_job_dir, remote_socket)
             VALUES (?1, 't', '! SP', ?2, ?3, ?4, ?5)",
            rusqlite::params![id, status, host, dir, sock],
        )
    }

    fn all_jobs(conn: &Connection) -> Vec<(String, String, Option<String>)> {
        let mut stmt = conn.prepare("SELECT id, status, remote_host FROM jobs ORDER BY id").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
    }

    /// Rule #9 on the migration: SQLite tests each added CHECK against every existing row, so the
    /// v21 arm applying at all over local and remote rows in every v20 state is the measurement that
    /// the CHECK forms are accepted through ADD COLUMN. Every row survives unchanged, both columns NULL.
    #[test]
    fn migrate_v20_to_v21_adds_null_cancel_columns_and_keeps_every_job() {
        let conn = v20_db_with_jobs();
        let before = all_jobs(&conn);
        migrate(&conn).expect("v20 -> v21");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(all_jobs(&conn), before, "no job row changed");
        let set: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM jobs WHERE cancel_requested_at IS NOT NULL OR cancel_sent_at IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(set, 0, "no existing job has a pending cancel");
        migrate(&conn).expect("v21 -> v21 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// NEGATIVE CONTROLS (bite): each v21 CHECK rejects its forbidden state, and allows the states
    /// o22.2 names. Without a CHECK its inserts/updates go through and this is red.
    #[test]
    fn migrate_v21_checks_reject_every_forbidden_pending_cancel_state() {
        let conn = v20_db_with_jobs();
        migrate(&conn).expect("v20 -> v21");
        let set = |id: &str, sql: &str| conn.execute(&format!("UPDATE jobs SET {sql} WHERE id = ?1"), [id]);
        const REQ: &str = "cancel_requested_at = '2026-10-17 10:00:00'";
        const BOTH: &str = "cancel_requested_at = '2026-10-17 10:00:00', cancel_sent_at = '2026-10-17 10:00:01'";

        // 1. `cancel_requested_at` only on a remote queued/running/cancelling job.
        for id in ["l-draft", "l-queued", "l-running", "l-parsed", "l-cancelled", "r-completed", "r-failed", "r-cancelled"] {
            assert!(set(id, REQ).is_err(), "{id}: a pending cancel here must be rejected");
        }
        for id in ["r-queued", "r-running"] {
            set(id, BOTH).unwrap_or_else(|e| panic!("{id}: {e}"));
        }
        set("r-running", "status = 'cancelling'").expect("a remote cancelling job keeps its pending cancel");

        // 2. `cancel_sent_at` only where `cancel_requested_at` is.
        assert!(set("r-queued", "cancel_requested_at = NULL").is_err(), "an Undo after the mark must not leave sent alone");
        insert_job_row(&conn, "r-new", "queued", true).unwrap();
        assert!(set("r-new", "cancel_sent_at = '2026-10-17 10:00:01'").is_err(), "sent without requested");

        // 3. `cancelling` only on a remote job.
        assert!(set("l-running", "status = 'cancelling'").is_err(), "a local job is never cancelling");
        assert!(insert_job_row(&conn, "l-new", "cancelling", false).is_err());
        insert_job_row(&conn, "r-new2", "cancelling", true).expect("a remote cancelling job");

        // A terminal write that keeps either column fails (the CHECK side of o22.2's rule).
        for keep in ["cancel_sent_at = NULL", ""] {
            let sql = format!("status = 'cancelled'{}{keep}", if keep.is_empty() { "" } else { ", " });
            assert!(set("r-queued", &sql).is_err(), "terminal with the request kept ({sql})");
        }
        set("r-queued", "status = 'cancelled', cancel_requested_at = NULL, cancel_sent_at = NULL")
            .expect("terminal with both cleared");
    }

    /// A v21 database holding local and remote jobs in every state a v21 row can be in (a pending
    /// cancel and a `cancelling` row included) — every arm up to v21 applied by `migrate` itself.
    fn v21_db_with_jobs() -> Connection {
        let conn = v20_db_with_jobs();
        migrate(&conn).unwrap();
        conn.execute_batch(
            "UPDATE settings SET value = '21' WHERE key = 'schema_version';
             ALTER TABLE jobs DROP COLUMN submit_pending_since;",
        )
        .unwrap();
        insert_job_row(&conn, "r-cancelling", "cancelling", true).unwrap();
        conn.execute("UPDATE jobs SET cancel_requested_at = '2026-10-17 10:00:00' WHERE id = 'r-running'", []).unwrap();
        assert!(!column_exists(&conn, "jobs", "submit_pending_since").unwrap());
        conn
    }

    /// Rule #9 on the migration: the v22 arm applying at all over local and remote rows in every v21
    /// state is the measurement that its CHECK form is accepted through ADD COLUMN. Every row survives
    /// unchanged, the new column NULL; `SCHEMA_VERSION` is 22 (o23.5).
    #[test]
    fn migrate_v21_to_v22_adds_a_null_pending_submit_and_keeps_every_job() {
        let conn = v21_db_with_jobs();
        let before = all_jobs(&conn);
        migrate(&conn).expect("v21 -> v22");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(all_jobs(&conn), before, "no job row changed");
        let set: i64 = conn
            .query_row("SELECT COUNT(*) FROM jobs WHERE submit_pending_since IS NOT NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(set, 0, "no existing job has a pending submit");
        let cancel: Option<String> =
            conn.query_row("SELECT cancel_requested_at FROM jobs WHERE id = 'r-running'", [], |r| r.get(0)).unwrap();
        assert_eq!(cancel.as_deref(), Some("2026-10-17 10:00:00"), "the v21 columns are kept");
        migrate(&conn).expect("v22 -> v22 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// NEGATIVE CONTROL (bite, o23.13.9): the v22 CHECK rejects a pending submit on a local row and on a
    /// remote row that is not `queued` (draft, running, cancelling, terminal), allows it on a remote
    /// `queued` row, and fails a status write off `queued` that keeps it. Without the CHECK every
    /// update goes through and this is red.
    #[test]
    fn migrate_v22_check_rejects_a_pending_submit_off_a_remote_queued_row() {
        let conn = v21_db_with_jobs();
        migrate(&conn).expect("v21 -> v22");
        let set = |id: &str, sql: &str| conn.execute(&format!("UPDATE jobs SET {sql} WHERE id = ?1"), [id]);
        const PENDING: &str = "submit_pending_since = '2026-10-19 10:00:00'";
        for id in ["l-draft", "l-queued", "l-running", "l-parsed", "l-cancelled", "r-running", "r-cancelling", "r-completed", "r-failed", "r-cancelled"] {
            assert!(set(id, PENDING).is_err(), "{id}: a pending submit here must be rejected");
        }
        insert_job_row(&conn, "r-draft", "draft", true).unwrap();
        assert!(set("r-draft", PENDING).is_err(), "a remote draft never holds a pending submit");
        set("r-queued", PENDING).expect("a remote queued job holds a pending submit");
        for status in ["running", "cancelling", "completed", "failed", "cancelled"] {
            assert!(set("r-queued", &format!("status = '{status}'")).is_err(), "{status} with the flag kept");
        }
        set("r-queued", "status = 'cancelled', submit_pending_since = NULL").expect("terminal with the flag cleared");
    }

    /// A v22 database holding server profiles in every state a v22 row can be in (stamped with
    /// facts, never tested, without a mask, a window) and a remote job on one of them — every arm up
    /// to v22 applied by `migrate` itself, then the v23 columns dropped.
    fn v22_db_with_profiles() -> Connection {
        let conn = v21_db_with_jobs();
        migrate(&conn).unwrap();
        conn.execute_batch(
            "UPDATE settings SET value = '22' WHERE key = 'schema_version';
             ALTER TABLE server_profiles DROP COLUMN host_facts_at;
             ALTER TABLE server_profiles DROP COLUMN disk_avail_bytes;
             ALTER TABLE server_profiles DROP COLUMN mem_total_kib;
             INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir, core_mask,
                 orca_version, openmpi_version, core_count, verified_at)
                 VALUES ('p-uni', 'uni', 'uni', '/opt/orca/orca', '/home/anton/.orcastudio', '0-23',
                         '6.1.1', '4.1.6', 48, '2026-11-01 10:00:00');
             INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir)
                 VALUES ('p-new', 'new', 'lab', '/opt/orca/orca', '/home/x/.orcastudio');
             INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir, availability_window)
                 VALUES ('p-window', 'w', 'lab2', '/opt/orca/orca', '/home/y/.orcastudio', '22:00-08:00');
             UPDATE jobs SET backend_id = 'p-uni' WHERE id = 'r-queued';",
        )
        .unwrap();
        assert!(!column_exists(&conn, "server_profiles", "mem_total_kib").unwrap());
        conn
    }

    type ProfileRow = (String, String, String, Option<String>, Option<String>, Option<i64>, Option<String>, i64, Option<String>);

    fn all_profiles(conn: &Connection) -> Vec<ProfileRow> {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, host, core_mask, orca_version, core_count, verified_at, slot_count, availability_window \
                 FROM server_profiles ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// v23 (ADR-024 o26.6): additive and nullable — every profile and job of a v22 database survives
    /// unchanged, the three host-fact columns NULL on every row (a profile verified before v23 has no
    /// measured facts: "unknown — re-run the connection test", never a stand-in); `SCHEMA_VERSION`
    /// is 23. NEGATIVE CONTROL: the columns `NOT NULL DEFAULT 0` → every existing profile reads 0 KiB
    /// of RAM and this is red.
    #[test]
    fn migrate_v22_to_v23_adds_null_host_facts_and_keeps_every_profile() {
        let conn = v22_db_with_profiles();
        let profiles = all_profiles(&conn);
        let jobs = all_jobs(&conn);
        assert_eq!(profiles.len(), 3);
        migrate(&conn).expect("v22 -> v23");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(all_profiles(&conn), profiles, "no profile row changed");
        assert_eq!(all_jobs(&conn), jobs, "no job row changed");
        let facts: Vec<(Option<i64>, Option<i64>, Option<String>)> = {
            let mut stmt = conn.prepare("SELECT mem_total_kib, disk_avail_bytes, host_facts_at FROM server_profiles ORDER BY id").unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(facts, vec![(None, None, None); 3], "every existing profile has unknown host facts");
        // Nullable both ways: a write of NULL over a value is accepted (a failed read, o26.6).
        conn.execute_batch(
            "UPDATE server_profiles SET mem_total_kib = 65795232, disk_avail_bytes = 78360924160, host_facts_at = datetime('now') WHERE id = 'p-uni';
             UPDATE server_profiles SET mem_total_kib = NULL WHERE id = 'p-uni';",
        )
        .expect("the facts are nullable");
        migrate(&conn).expect("v23 -> v23 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// The migration on a copy of a real v22 database (rule #9). Run by hand on a scratch copy:
    /// `ORCASTUDIO_V22_DB_COPY=/scratch/orcastudio.db cargo test real_v22_db_copy -- --ignored`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V22_DB_COPY = a scratch copy of a real v22 orcastudio.db"]
    fn real_v22_db_copy_migrates_to_v23_without_touching_profiles_or_jobs() {
        let Ok(path) = std::env::var("ORCASTUDIO_V22_DB_COPY") else {
            panic!("set ORCASTUDIO_V22_DB_COPY to a scratch copy of a v22 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 22, "the copy must be a v22 database");
        let (profiles, jobs) = (all_profiles(&conn), all_jobs(&conn));
        migrate(&conn).expect("v22 -> v23 on the real copy");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!((all_profiles(&conn), all_jobs(&conn)), (profiles.clone(), jobs.clone()), "nothing changed");
        eprintln!("migrated {} profiles, {} jobs", profiles.len(), jobs.len());
    }

    // --- v24: the MCP tables and the four `jobs` columns (ADR-027 decision 5) -------------------

    /// The column names of `table`, in order.
    fn column_names(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).unwrap();
        stmt.query_map([], |r| r.get::<_, String>(1)).unwrap().map(Result::unwrap).collect()
    }

    /// Every row of `table`, every one of `cols`, as raw SQLite values, in rowid order: the
    /// strongest "nothing changed" a migration test can state. `settings.schema_version` is left
    /// out: it is the migration's one intended write.
    fn full_rows(conn: &Connection, table: &str, cols: &[String]) -> Vec<Vec<rusqlite::types::Value>> {
        let skip = if table == "settings" { "WHERE key <> 'schema_version'" } else { "" };
        let sql = format!("SELECT {} FROM {table} {skip} ORDER BY rowid", cols.join(", "));
        let mut stmt = conn.prepare(&sql).unwrap();
        stmt.query_map([], |r| (0..cols.len()).map(|i| r.get::<_, rusqlite::types::Value>(i)).collect())
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// Every user table except the v24 ones, with its v23 columns and every row's values.
    fn snapshot_v23_tables(conn: &Connection) -> Vec<(String, Vec<String>, Vec<Vec<rusqlite::types::Value>>)> {
        snapshot_tables(conn, "AND name NOT LIKE 'mcp_%'")
    }

    /// Every user table (`extra` narrows the set), with its current columns and every row's values.
    fn snapshot_tables(conn: &Connection, extra: &str) -> Vec<(String, Vec<String>, Vec<Vec<rusqlite::types::Value>>)> {
        let tables: Vec<String> = {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
                     AND name NOT LIKE 'manual_fts%' {extra} ORDER BY name"
                ))
                .unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        tables
            .into_iter()
            .map(|t| {
                let cols = column_names(conn, &t);
                let rows = full_rows(conn, &t, &cols);
                (t, cols, rows)
            })
            .collect()
    }

    /// The literal value seeded in every column of the v23 job row `full` — every column non-NULL
    /// (a remote `queued` job holding a pending cancel and a pending submit satisfies every v20–v22
    /// CHECK at once), so a v24 arm that NULLs or overwrites any existing column changes a value
    /// this list names. The fixture asserts the list covers the v23 `jobs` table exactly.
    fn full_v23_job() -> Vec<(&'static str, rusqlite::types::Value)> {
        use rusqlite::types::Value::{Integer, Real, Text};
        let t = |s: &str| Text(s.to_string());
        vec![
            ("id", t("full")),
            ("title", t("full row")),
            ("input_content", t("! r2SCAN-3c Opt\n* xyz 0 1\nH 0 0 0\nH 0 0 0.74\n*\n")),
            ("status", t("queued")),
            ("job_dir", t("/data/jobs/full")),
            ("energy", Real(-1.1754)),
            ("wall_time", Real(12.5)),
            ("error_message", t("an old note")),
            ("created_at", t("2026-11-01 08:00:00")),
            ("started_at", t("2026-11-01 08:01:00")),
            ("completed_at", t("2026-11-01 08:02:00")),
            ("scene_json", t("{\"version\":2}")),
            ("index_map_json", t("{\"skipped\":\"x\"}")),
            ("scene_log_json", t("[]")),
            ("pathway_id", t("pw-1")),
            ("source_ensemble_job_id", t("src")),
            ("source_conformer_index", Integer(3)),
            ("group_id", t("g-child")),
            ("aux_files_json", t("{\"product.xyz\":\"2\"}")),
            ("backend_id", t("p-uni")),
            ("remote_host", t("uni")),
            ("remote_job_dir", t("/r/jobs/full")),
            ("remote_socket", t("/r/tsp/slot0.sock")),
            ("cancel_requested_at", t("2026-11-01 09:00:00")),
            ("cancel_sent_at", t("2026-11-01 09:00:05")),
            ("submit_pending_since", t("2026-11-01 08:59:00")),
        ]
    }

    /// The same for the v23 server profile `p-uni`.
    fn full_v23_profile() -> Vec<(&'static str, rusqlite::types::Value)> {
        use rusqlite::types::Value::{Integer, Text};
        let t = |s: &str| Text(s.to_string());
        vec![
            ("id", t("p-uni")),
            ("name", t("uni")),
            ("host", t("uni")),
            ("remote_orca_path", t("/opt/orca/orca")),
            ("remote_scratch_dir", t("/home/anton/.orcastudio")),
            ("core_mask", t("0-23")),
            ("orca_version", t("6.1.1")),
            ("openmpi_version", t("4.1.6")),
            ("core_count", Integer(48)),
            ("verified_at", t("2026-11-01 10:00:00")),
            ("created_at", t("2026-10-01 10:00:00")),
            ("slot_count", Integer(1)),
            ("availability_window", t("22:00-08:00")),
            ("mem_total_kib", Integer(65795232)),
            ("disk_avail_bytes", Integer(78360924160)),
            ("host_facts_at", t("2026-11-01 10:00:00")),
        ]
    }

    /// Insert `row` into `table` by its column names.
    fn insert_full(conn: &Connection, table: &str, row: &[(&str, rusqlite::types::Value)]) {
        let cols: Vec<&str> = row.iter().map(|(c, _)| *c).collect();
        let marks: Vec<String> = (1..=row.len()).map(|i| format!("?{i}")).collect();
        let sql = format!("INSERT INTO {table} ({}) VALUES ({})", cols.join(", "), marks.join(", "));
        conn.execute(&sql, rusqlite::params_from_iter(row.iter().map(|(_, v)| v))).unwrap();
    }

    /// Every seeded value still reads back literally.
    fn assert_full(conn: &Connection, table: &str, id: &str, row: &[(&str, rusqlite::types::Value)]) {
        for (col, want) in row {
            let got: rusqlite::types::Value =
                conn.query_row(&format!("SELECT {col} FROM {table} WHERE id = ?1"), [id], |r| r.get(0)).unwrap();
            assert_eq!(&got, want, "{table}.{col} of {id}");
        }
    }

    /// A real v23 database the v24 arm has **never** run on (MED-1): a fresh database migrated by
    /// `migrate_to(.., 23)`, then seeded — the job `full` and the profile `p-uni` with every column
    /// non-NULL, plus local and remote jobs in the other states a v23 row can be in, a group tree,
    /// a reaction and pathway, a molecule and a results row.
    fn v23_db_with_jobs() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key, value) VALUES ('schema_version', '1');",
        )
        .unwrap();
        migrate_to(&conn, 23).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 23);
        assert!(!column_exists(&conn, "jobs", "origin").unwrap());
        assert!(!column_exists(&conn, "mcp_grants", "id").unwrap());
        let job_cols: Vec<String> = full_v23_job().iter().map(|(c, _)| c.to_string()).collect();
        assert_eq!(column_names(&conn, "jobs"), job_cols, "the seeded job names every v23 column");
        let profile_cols: Vec<String> = full_v23_profile().iter().map(|(c, _)| c.to_string()).collect();
        assert_eq!(column_names(&conn, "server_profiles"), profile_cols, "the seeded profile names every v23 column");

        insert_full(&conn, "server_profiles", &full_v23_profile());
        conn.execute_batch(
            "INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir)
                 VALUES ('p-new', 'new', 'lab', '/opt/orca/orca', '/home/x/.orcastudio');
             INSERT INTO groups (id, name, parent_id, created_at) VALUES ('g-root', 'root', NULL, '2026-10-01 00:00:00');
             INSERT INTO groups (id, name, parent_id, created_at) VALUES ('g-child', 'child', 'g-root', '2026-10-01 00:00:01');
             INSERT INTO reactions (id, name, description, created_at) VALUES ('r-1', 'cyclization', 'sultone', '2026-10-01 00:00:02');
             INSERT INTO pathways (id, reaction_id, label, created_at) VALUES ('pw-1', 'r-1', 'endo', '2026-10-01 00:00:03');
             INSERT INTO molecules (id, name, formula, xyz, charge, multiplicity) VALUES ('m-1', 'water', 'H2O', '3\n\nO 0 0 0\nH 0 0.76 0.59\nH 0 -0.76 0.59\n', -1, 2);",
        )
        .unwrap();
        insert_job_row(&conn, "src", "completed", false).unwrap();
        insert_full(&conn, "jobs", &full_v23_job());
        for (id, status, remote) in [
            ("l-draft", "draft", false),
            ("l-queued", "queued", false),
            ("l-running", "running", false),
            ("l-parsed", "parsed", false),
            ("l-cancelled", "cancelled", false),
            ("r-running", "running", true),
            ("r-cancelling", "cancelling", true),
            ("r-completed", "completed", true),
            ("r-failed", "failed", true),
            ("r-lost", "lost", true),
        ] {
            insert_job_row(&conn, id, status, remote).unwrap();
        }
        conn.execute(
            "INSERT INTO results (job_id, final_energy_eh, data_json, parser_version) VALUES ('l-parsed', -76.4, '{}', 1)",
            [],
        )
        .unwrap();
        conn
    }

    /// v24 on a fresh database: the three objects exist, `jobs` has the four columns, and a new
    /// row defaults to `origin = 'user'` with the rest NULL.
    #[test]
    fn fresh_db_migrates_to_v24_with_the_mcp_tables() {
        let dir = std::env::temp_dir().join(format!("orcastudio-v24-fresh-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        assert!(SCHEMA_VERSION >= 24);
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for col in ["origin", "mcp_reasons", "grant_id", "mcp_state"] {
            assert!(column_exists(&conn, "jobs", col).unwrap(), "jobs.{col}");
        }
        for col in ["id", "created_at", "expires_at", "revoked_at", "targets", "levels", "max_jobs", "max_in_flight", "charged_jobs"] {
            assert!(column_exists(&conn, "mcp_grants", col).unwrap(), "mcp_grants.{col}");
        }
        for col in ["id", "at", "tool", "args", "disposition", "reasons", "job_id", "grant_id"] {
            assert!(column_exists(&conn, "mcp_audit", col).unwrap(), "mcp_audit.{col}");
        }
        conn.execute("INSERT INTO jobs (id, title, input_content) VALUES ('n', 't', '! SP')", []).unwrap();
        let row: (String, Option<String>, Option<String>, Option<String>) = conn
            .query_row("SELECT origin, mcp_reasons, grant_id, mcp_state FROM jobs WHERE id = 'n'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        assert_eq!(row, ("user".into(), None, None, None));
        migrate(&conn).expect("v24 -> v24 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Rule #9 on the migration (ADR-027 M1b): every table a v23 database had keeps every row and
    /// every value, column for column, and the fully seeded job and profile keep their literal
    /// values; every existing job reads `origin = 'user'` with the three other columns NULL; no
    /// grant exists. The fixture never ran the v24 arm, so a destructive write in it is seen here.
    /// NEGATIVE CONTROLS: the `origin` default `'mcp'`; `UPDATE jobs SET backend_id = NULL` in the
    /// v24 arm; `UPDATE jobs SET error_message = 'x'` in the v24 arm → each red.
    #[test]
    fn migrate_v23_to_v24_keeps_every_row_and_defaults_origin_to_user() {
        let conn = v23_db_with_jobs();
        let before = snapshot_v23_tables(&conn);
        assert!(before.iter().any(|(t, _, rows)| t == "jobs" && rows.len() == 12), "the fixture has its 12 jobs");
        migrate(&conn).expect("v23 -> v24");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: no row changed");
        }
        // The literal seeded values, against a fixture the v24 arm never ran on (MED-1).
        assert_full(&conn, "jobs", "full", &full_v23_job());
        assert_full(&conn, "server_profiles", "p-uni", &full_v23_profile());
        let mcp: Vec<(String, Option<String>, Option<String>, Option<String>)> = {
            let mut stmt = conn.prepare("SELECT origin, mcp_reasons, grant_id, mcp_state FROM jobs ORDER BY id").unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(mcp, vec![("user".to_string(), None, None, None); 12], "every existing job is the user's, uncharged");
        let grants: i64 = conn.query_row("SELECT COUNT(*) FROM mcp_grants", [], |r| r.get(0)).unwrap();
        assert_eq!(grants, 0);
        migrate(&conn).expect("v24 -> v24 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// NEGATIVE CONTROL for the guarded ALTERs: re-running the v24 arm over a database that already
    /// has its columns (the version set back to 23, nothing dropped) is a no-op, not a "duplicate
    /// column" error. Make an ALTER unguarded and this is red.
    #[test]
    fn the_v24_arm_reruns_over_its_own_columns() {
        let conn = v23_db_with_jobs();
        migrate(&conn).expect("v23 -> v24");
        conn.execute("UPDATE settings SET value = '23' WHERE key = 'schema_version'", []).unwrap();
        migrate(&conn).expect("the v24 arm again, over its own columns and tables");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// A migrated v24 database with one grant `g1` (unrevoked, 3 jobs, 1 charged).
    fn v24_db_with_a_grant() -> Connection {
        let conn = v23_db_with_jobs();
        migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO mcp_grants (id, expires_at, targets, levels, max_jobs, max_in_flight, charged_jobs) \
             VALUES ('g1', '2099-01-01 00:00:00', '[\"local\"]', '[]', 3, 1, 1)",
            [],
        )
        .unwrap();
        conn
    }

    /// NEGATIVE CONTROLS (bite): each v24 CHECK rejects its forbidden state and allows the states
    /// decision 5 names. Without a CHECK its write goes through and this is red.
    #[test]
    fn the_v24_checks_reject_every_forbidden_state() {
        let conn = v24_db_with_a_grant();
        let set = |id: &str, sql: &str| conn.execute(&format!("UPDATE jobs SET {sql} WHERE id = ?1"), [id]);
        // origin
        assert!(set("l-draft", "origin = 'claude'").is_err(), "origin is 'user' or 'mcp'");
        assert!(set("l-draft", "origin = NULL").is_err(), "origin is NOT NULL");
        // grant_id: only on an MCP job, and only a grant that exists (the FK, enforced: rule #10
        // record of SQLITE_DEFAULT_FOREIGN_KEYS=1 in the v13/v14 notes).
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        assert!(set("l-draft", "grant_id = 'g1'").is_err(), "a user job is never charged");
        assert!(set("l-draft", "origin = 'mcp', grant_id = 'nope'").is_err(), "the FK refuses a missing grant");
        set("l-draft", "origin = 'mcp', grant_id = 'g1'").expect("an MCP job charged to g1");
        // mcp_state: only 'submitting', and only on a charged job.
        assert!(set("l-draft", "mcp_state = 'busy'").is_err(), "only 'submitting'");
        set("l-draft", "mcp_state = 'submitting'").expect("a charged MCP draft in step B");
        assert!(set("l-draft", "grant_id = NULL").is_err(), "a refund that keeps the flag");
        set("l-draft", "grant_id = NULL, mcp_state = NULL").expect("a refund clears both");
        assert!(set("l-queued", "origin = 'mcp', mcp_state = 'submitting'").is_err(), "submitting without a grant");
        // charged_jobs: never negative, never above max_jobs.
        let charge = |n: &str| conn.execute(&format!("UPDATE mcp_grants SET charged_jobs = {n} WHERE id = 'g1'"), []);
        assert!(charge("-1").is_err(), "charged_jobs below 0");
        assert!(charge("4").is_err(), "charged_jobs above max_jobs");
        charge("3").expect("charged_jobs == max_jobs");
        charge("0").expect("charged_jobs == 0");
        // max_jobs and max_in_flight at least 1.
        for (col, v) in [("max_jobs", 0), ("max_in_flight", 0)] {
            assert!(conn.execute(&format!("UPDATE mcp_grants SET {col} = {v} WHERE id = 'g1'"), []).is_err(), "{col} = {v}");
        }
        // mcp_audit: bounded args, the three dispositions or NULL.
        let audit = |args: &str, disp: &str| {
            conn.execute(
                &format!("INSERT INTO mcp_audit (tool, args, disposition) VALUES ('create_job', ?1, {disp})"),
                [args],
            )
        };
        audit(&"x".repeat(MCP_AUDIT_ARGS_MAX_CHARS), "'refused'").expect("args at the bound");
        assert!(audit(&"x".repeat(MCP_AUDIT_ARGS_MAX_CHARS + 1), "'refused'").is_err(), "args above the bound");
        assert!(audit("{}", "'maybe'").is_err(), "an unknown disposition");
        audit("{}", "NULL").expect("a read tool's row has no disposition");
    }

    /// The one-unrevoked invariant is the database's (ADR-027 decision 5): a raw second unrevoked
    /// INSERT is refused by the expression index; a revoked one, and a new one after a revoke, are
    /// accepted. NEGATIVE CONTROL: the column-form index `ON mcp_grants(revoked_at) WHERE …` in
    /// `create_mcp_tables` → the second INSERT goes through and this is red.
    #[test]
    fn the_expression_index_refuses_a_second_unrevoked_grant() {
        let conn = v24_db_with_a_grant();
        let insert = |id: &str, revoked: Option<&str>| {
            conn.execute(
                "INSERT INTO mcp_grants (id, expires_at, revoked_at, targets, levels, max_jobs, max_in_flight) \
                 VALUES (?1, '2099-01-01 00:00:00', ?2, '[]', '[]', 1, 1)",
                rusqlite::params![id, revoked],
            )
        };
        assert!(insert("g2", None).is_err(), "a second unrevoked grant");
        insert("g0", Some("2026-11-01 00:00:00")).expect("a revoked grant beside the unrevoked one");
        conn.execute("UPDATE mcp_grants SET revoked_at = '2026-11-19 00:00:00' WHERE id = 'g1'", []).unwrap();
        insert("g2", None).expect("a new grant once g1 is revoked");
        assert!(conn.execute("UPDATE mcp_grants SET revoked_at = NULL WHERE id = 'g1'", []).is_err(), "un-revoking g1 beside g2");
    }

    /// The measurement behind the expression form (rule #10, re-run on the bundled SQLite): the
    /// column-form partial unique index accepts two unrevoked rows, because NULLs are distinct in a
    /// UNIQUE index. If SQLite ever changed that, this goes red and the note in the v24 doc is stale.
    #[test]
    fn the_column_form_index_would_enforce_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE g (id TEXT PRIMARY KEY, revoked_at TEXT);
             CREATE UNIQUE INDEX g_col ON g(revoked_at) WHERE revoked_at IS NULL;
             INSERT INTO g (id) VALUES ('a');
             INSERT INTO g (id) VALUES ('b');",
        )
        .expect("the column form admits a second NULL");
    }

    // --- v25: `jobs.mcp_target` (ADR-027 M4c amendment, item 2) ------------------------------------

    /// A real v24 database the v25 arm has **never** run on (MED-1, as for v24): [`v23_db_with_jobs`]
    /// migrated by `migrate_to(.., 24)`, then a grant `g1`, the fully seeded job `full` made an MCP job
    /// with every v24 column set (so every column of that row is non-NULL), a PROPOSED and a queued MCP
    /// job, and an audit row.
    fn v24_db_with_mcp_jobs() -> Connection {
        let conn = v23_db_with_jobs();
        migrate_to(&conn, 24).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 24);
        assert!(!column_exists(&conn, "jobs", "mcp_target").unwrap(), "the v25 arm never ran");
        conn.execute_batch(
            "INSERT INTO mcp_grants (id, expires_at, targets, levels, max_jobs, max_in_flight, charged_jobs) \
                 VALUES ('g1', '2099-01-01 00:00:00', '[\"p-uni\"]', '[]', 5, 2, 2);
             UPDATE jobs SET origin = 'mcp', mcp_reasons = '[{\"row\":\"submit\",\"message\":\"m\"}]', grant_id = 'g1', \
                 mcp_state = 'submitting' WHERE id = 'full';
             INSERT INTO jobs (id, title, input_content, status, origin, mcp_reasons) \
                 VALUES ('m-proposed', 't', '! SP', 'draft', 'mcp', '[{\"row\":\"P1\",\"message\":\"new species\"}]');
             INSERT INTO jobs (id, title, input_content, status, origin, grant_id) \
                 VALUES ('m-queued', 't', '! SP', 'queued', 'mcp', 'g1');
             INSERT INTO mcp_audit (tool, args, disposition, reasons, job_id, grant_id) \
                 VALUES ('create_job', '{}', 'proposed', '[]', 'm-proposed', NULL);",
        )
        .unwrap();
        let nulls: i64 = conn
            .query_row(
                &format!(
                    "SELECT {} FROM jobs WHERE id = 'full'",
                    column_names(&conn, "jobs").iter().map(|c| format!("({c} IS NULL)")).collect::<Vec<_>>().join(" + ")
                ),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(nulls, 0, "every v24 column of `full` is set");
        conn
    }

    /// v25 on a fresh database: `jobs.mcp_target` exists, and a new row has it NULL.
    #[test]
    fn fresh_db_migrates_to_v25_with_mcp_target() {
        let dir = std::env::temp_dir().join(format!("orcastudio-v25-fresh-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        assert!(SCHEMA_VERSION >= 25);
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert!(column_exists(&conn, "jobs", "mcp_target").unwrap());
        conn.execute("INSERT INTO jobs (id, title, input_content) VALUES ('n', 't', '! SP')", []).unwrap();
        let t: Option<String> = conn.query_row("SELECT mcp_target FROM jobs WHERE id = 'n'", [], |r| r.get(0)).unwrap();
        assert_eq!(t, None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Rule #9 on the v25 migration: every table of a real v24 database (the MCP tables included)
    /// keeps every row and every value, column for column — the fully seeded `full` among them — and
    /// every job reads `mcp_target` NULL. NEGATIVE CONTROL (`ctl:v25_full_row`): an
    /// `UPDATE jobs SET mcp_reasons = NULL` (or any write of an existing column) in the v25 arm → red.
    #[test]
    fn migrate_v24_to_v25_keeps_every_row_and_leaves_mcp_target_null() {
        let conn = v24_db_with_mcp_jobs();
        let before = snapshot_tables(&conn, "");
        assert!(before.iter().any(|(t, _, rows)| t == "jobs" && rows.len() == 14), "the fixture has its 14 jobs");
        assert!(before.iter().any(|(t, _, rows)| t == "mcp_grants" && rows.len() == 1));
        migrate(&conn).expect("v24 -> v25");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "[ctl:v25_full_row] {table}: no row changed");
        }
        let set: i64 = conn.query_row("SELECT COUNT(*) FROM jobs WHERE mcp_target IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(set, 0, "no backfill: every existing job's mcp_target is NULL");
        migrate(&conn).expect("v25 -> v25 no-op");
    }

    /// NEGATIVE CONTROL for the guarded ALTER (`ctl:v25_guard`): re-running the v25 arm over a database
    /// that already has the column (the version set back to 24, nothing dropped) is a no-op, not a
    /// "duplicate column" error, and keeps a stored value. Make the ALTER unguarded and this is red.
    #[test]
    fn the_v25_arm_reruns_over_its_own_column() {
        let conn = v24_db_with_mcp_jobs();
        migrate(&conn).expect("v24 -> v25");
        conn.execute("UPDATE jobs SET mcp_target = 'local' WHERE id = 'm-proposed'", []).unwrap();
        conn.execute("UPDATE settings SET value = '24' WHERE key = 'schema_version'", []).unwrap();
        let rerun = migrate(&conn);
        assert!(rerun.is_ok(), "[ctl:v25_guard] the v25 arm again, over its own column: {rerun:?}");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let t: Option<String> = conn.query_row("SELECT mcp_target FROM jobs WHERE id = 'm-proposed'", [], |r| r.get(0)).unwrap();
        assert_eq!(t.as_deref(), Some("local"), "the re-run keeps a stored target");
    }

    /// The v25 CHECK (`ctl:v25_check_user`, `ctl:v25_check_empty`): `mcp_target` only on an MCP row,
    /// never `''`; NULL anywhere; `local` and a profile id on an MCP row. A row holding a target
    /// cannot be turned into a user row. No FK: deleting the profile leaves the value. NEGATIVE
    /// CONTROLS: drop `origin = 'mcp'` from the CHECK → the user row is accepted → red; drop
    /// `mcp_target <> ''` → `''` is accepted → red.
    #[test]
    fn the_v25_check_rejects_a_user_row_and_an_empty_target() {
        let conn = v24_db_with_mcp_jobs();
        migrate(&conn).unwrap();
        let set = |id: &str, sql: &str| conn.execute(&format!("UPDATE jobs SET {sql} WHERE id = ?1"), [id]);
        assert!(set("l-draft", "mcp_target = 'local'").is_err(), "[ctl:v25_check_user] a user row with mcp_target");
        assert!(set("m-proposed", "mcp_target = ''").is_err(), "[ctl:v25_check_empty] an MCP row with ''");
        set("m-proposed", "mcp_target = 'local'").expect("local on an MCP row");
        set("m-queued", "mcp_target = 'p-uni'").expect("a profile id on an MCP row");
        assert!(set("m-proposed", "origin = 'user'").is_err(), "a row with a target stays Claude's");
        set("l-draft", "mcp_target = NULL").expect("NULL on a user row");
        let fks: Vec<String> = {
            let mut stmt = conn.prepare("SELECT \"from\" FROM pragma_foreign_key_list('jobs')").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        assert!(!fks.iter().any(|c| c == "mcp_target"), "no FK on mcp_target: {fks:?}");
        conn.execute("UPDATE jobs SET backend_id = NULL WHERE backend_id = 'p-uni'", []).unwrap();
        conn.execute("DELETE FROM server_profiles WHERE id = 'p-uni'", []).unwrap();
        let t: Option<String> = conn.query_row("SELECT mcp_target FROM jobs WHERE id = 'm-queued'", [], |r| r.get(0)).unwrap();
        assert_eq!(t.as_deref(), Some("p-uni"), "a deleted profile leaves the value");
    }

    /// The v25 migration on a copy of a real v24 database (rule #9). Every table keeps every row and
    /// every value, column for column; no job gains a target; the integrity and FK checks pass. Run by
    /// hand on a scratch copy — this test migrates the file it is given:
    /// `ORCASTUDIO_V24_DB_COPY=/scratch/orcastudio.db cargo test real_v24_db_copy -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V24_DB_COPY = a scratch copy of a real v24 orcastudio.db"]
    fn real_v24_db_copy_migrates_to_v25_without_touching_any_row() {
        let Ok(path) = std::env::var("ORCASTUDIO_V24_DB_COPY") else {
            panic!("set ORCASTUDIO_V24_DB_COPY to a scratch copy of a v24 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 24, "the copy must be a v24 database");
        let before = snapshot_tables(&conn, "");
        migrate(&conn).expect("v24 -> v25 on the real copy");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: no row changed");
            eprintln!("{table}: {} rows, {} columns unchanged", rows.len(), cols.len());
        }
        let set: i64 = conn.query_row("SELECT COUNT(*) FROM jobs WHERE mcp_target IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(set, 0, "no backfill");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        let fk_violations: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk_violations, 0);
        eprintln!("v24 -> v25: {} tables unchanged; integrity {integrity}; 0 FK violations", before.len());
    }

    // --- v26: `molecules.group_id` (ADR-030 §5, unit U3) -------------------------------------------

    /// The literal value seeded in every column of the v25 library molecule `m-full` — every column
    /// non-NULL, so a v26 arm that NULLs or overwrites an existing column changes a value this list
    /// names. The fixture asserts the list covers the v25 `molecules` table exactly.
    fn full_v25_molecule() -> Vec<(&'static str, rusqlite::types::Value)> {
        use rusqlite::types::Value::{Integer, Text};
        let t = |s: &str| Text(s.to_string());
        vec![
            ("id", t("m-full")),
            ("name", t("TS1_plusA")),
            ("formula", t("C2H4O3S")),
            ("xyz", t("2\nendpoint\nS 0 0 0\nO 0 0 1.45\n")),
            ("charge", Integer(-1)),
            ("multiplicity", Integer(2)),
            ("tags", t("sultone,endpoint")),
            ("created_at", t("2026-12-01 10:00:00")),
            ("is_reagent", Integer(0)),
        ]
    }

    /// A real v25 database the v26 arm has **never** run on (MED-1, as for v24/v25):
    /// [`v24_db_with_mcp_jobs`] migrated by `migrate_to(.., 25)`, then the fully seeded library
    /// molecule `m-full` and a reagent `m-reagent` beside the v23 fixture's `m-1`.
    fn v25_db_with_molecules() -> Connection {
        let conn = v24_db_with_mcp_jobs();
        migrate_to(&conn, 25).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 25);
        assert!(!column_exists(&conn, "molecules", "group_id").unwrap(), "the v26 arm never ran");
        let cols: Vec<String> = full_v25_molecule().iter().map(|(c, _)| c.to_string()).collect();
        assert_eq!(column_names(&conn, "molecules"), cols, "the seeded molecule names every v25 column");
        insert_full(&conn, "molecules", &full_v25_molecule());
        conn.execute(
            "INSERT INTO molecules (id, name, xyz, charge, is_reagent) VALUES ('m-reagent', 'K+', '1\nK\nK 0 0 0\n', 1, 1)",
            [],
        )
        .unwrap();
        conn
    }

    /// The molecules' `group_id`s, by id.
    fn molecule_groups(conn: &Connection) -> Vec<(String, Option<String>)> {
        let mut stmt = conn.prepare("SELECT id, group_id FROM molecules ORDER BY id").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    }

    /// v26 on a fresh database: `molecules.group_id` exists, a new row has it NULL, and it is an FK to
    /// `groups(id)` with `ON DELETE SET NULL` (the v16 `jobs.group_id` form).
    #[test]
    fn fresh_db_migrates_to_v26_with_molecule_group_id() {
        let dir = std::env::temp_dir().join(format!("orcastudio-v26-fresh-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        assert!(SCHEMA_VERSION >= 26);
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert!(column_exists(&conn, "molecules", "group_id").unwrap());
        conn.execute("INSERT INTO molecules (id, name, xyz) VALUES ('n', 'n', '1\n\nH 0 0 0\n')", []).unwrap();
        let g: Option<String> = conn.query_row("SELECT group_id FROM molecules WHERE id = 'n'", [], |r| r.get(0)).unwrap();
        assert_eq!(g, None);
        let fk: (String, String, String) = conn
            .query_row(
                "SELECT \"table\", \"to\", on_delete FROM pragma_foreign_key_list('molecules') WHERE \"from\" = 'group_id'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(fk, ("groups".into(), "id".into(), "SET NULL".into()));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Rule #9 on the v26 migration: every table of a real v25 database keeps every row and every
    /// value, column for column — the fully seeded `m-full` and the reagent among them — and every
    /// molecule reads `group_id` NULL (no project). NEGATIVE CONTROL (`ctl:v26_full_row`): an
    /// `UPDATE molecules SET tags = ''` (or any write of an existing column) in the v26 arm → red;
    /// the arm not gated / not adding the column → the `group_id` read is red.
    #[test]
    fn migrate_v25_to_v26_keeps_every_row_and_leaves_group_id_null() {
        let conn = v25_db_with_molecules();
        let before = snapshot_tables(&conn, "");
        assert!(before.iter().any(|(t, _, rows)| t == "molecules" && rows.len() == 3), "the fixture has its 3 molecules");
        assert!(before.iter().any(|(t, _, rows)| t == "jobs" && rows.len() == 14), "and its 14 jobs");
        migrate(&conn).expect("v25 -> v26");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "[ctl:v26_full_row] {table}: no row changed");
        }
        assert_full(&conn, "molecules", "m-full", &full_v25_molecule());
        assert_eq!(
            molecule_groups(&conn),
            vec![("m-1".into(), None), ("m-full".into(), None), ("m-reagent".into(), None)],
            "[ctl:v26_null] no backfill: every existing molecule has no project"
        );
        migrate(&conn).expect("v26 -> v26 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// NEGATIVE CONTROL for the guarded ALTER (`ctl:v26_guard`): re-running the v26 arm over a database
    /// that already has the column (the version set back to 25, nothing dropped) is a no-op, not a
    /// "duplicate column" error, and keeps a stored value. Make the ALTER unguarded and this is red.
    #[test]
    fn the_v26_arm_reruns_over_its_own_column() {
        let conn = v25_db_with_molecules();
        migrate(&conn).expect("v25 -> v26");
        conn.execute("UPDATE molecules SET group_id = 'g-child' WHERE id = 'm-full'", []).unwrap();
        conn.execute("UPDATE settings SET value = '25' WHERE key = 'schema_version'", []).unwrap();
        let rerun = migrate(&conn);
        assert!(rerun.is_ok(), "[ctl:v26_guard] the v26 arm again, over its own column: {rerun:?}");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let g: Option<String> = conn.query_row("SELECT group_id FROM molecules WHERE id = 'm-full'", [], |r| r.get(0)).unwrap();
        assert_eq!(g.as_deref(), Some("g-child"), "the re-run keeps a stored group");
    }

    /// The v26 FK, enforced (FKs are ON by the bundled SQLite's compile default — the v14 note): a
    /// molecule cannot name a missing group, and a group row removed **outside** `delete_group_conn`
    /// drops its molecules to NULL — the fallback only; the command promotes them to the parent.
    #[test]
    fn the_v26_fk_refuses_a_missing_group_and_falls_back_to_null() {
        let conn = v25_db_with_molecules();
        migrate(&conn).unwrap();
        assert!(
            conn.execute("UPDATE molecules SET group_id = 'no-such-group' WHERE id = 'm-full'", []).is_err(),
            "the FK refuses a missing group"
        );
        conn.execute("INSERT INTO groups (id, name, parent_id) VALUES ('g-leaf', 'leaf', 'g-child')", []).unwrap();
        conn.execute("UPDATE molecules SET group_id = 'g-leaf' WHERE id = 'm-full'", []).unwrap();
        conn.execute("DELETE FROM groups WHERE id = 'g-leaf'", []).unwrap();
        let g: Option<String> = conn.query_row("SELECT group_id FROM molecules WHERE id = 'm-full'", [], |r| r.get(0)).unwrap();
        assert_eq!(g, None, "ON DELETE SET NULL: the raw delete drops the molecule to no project");
    }

    /// The v26 migration on a copy of a real v25 database (rule #9). Every table keeps every row and
    /// every value, column for column; every molecule has no group; the integrity and FK checks pass.
    /// Run by hand on a scratch copy — this test migrates the file it is given:
    /// `ORCASTUDIO_V25_DB_COPY=/scratch/orcastudio.db cargo test real_v25_db_copy -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V25_DB_COPY = a scratch copy of a real v25 orcastudio.db"]
    fn real_v25_db_copy_migrates_to_v26_without_touching_any_row() {
        let Ok(path) = std::env::var("ORCASTUDIO_V25_DB_COPY") else {
            panic!("set ORCASTUDIO_V25_DB_COPY to a scratch copy of a v25 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 25, "the copy must be a v25 database");
        let before = snapshot_tables(&conn, "");
        migrate(&conn).expect("v25 -> v26 on the real copy");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: no row changed");
            eprintln!("{table}: {} rows, {} columns unchanged", rows.len(), cols.len());
        }
        let (molecules, grouped): (i64, i64) = conn
            .query_row("SELECT COUNT(*), COUNT(group_id) FROM molecules", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(grouped, 0, "no backfill: every molecule has no project");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        let fk_violations: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk_violations, 0);
        eprintln!(
            "v25 -> v26: {} tables unchanged; {molecules} molecules, all group_id NULL; integrity {integrity}; 0 FK violations",
            before.len()
        );
    }

    // --- v27: the lineage columns (ADR-031 §1, unit L2) -------------------------------------------

    /// A real v26 database the v27 arm has **never** run on (MED-1, as for v24–v26):
    /// [`v25_db_with_molecules`] migrated by `migrate_to(.., 26)`, a molecule filed in a group, and an
    /// MCP audit row whose `source` names a job — the row the startup pass reads, never this migration.
    /// The fully seeded job `full` carries the v15 re-opt pair (`src`, 3), so a migration that
    /// backfilled a ref by SQL would change it.
    fn v26_db_with_lineage_material() -> Connection {
        let conn = v25_db_with_molecules();
        migrate_to(&conn, 26).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 26);
        assert!(!column_exists(&conn, "jobs", "source_ref").unwrap(), "the v27 arm never ran");
        conn.execute_batch(
            "UPDATE molecules SET group_id = 'g-child' WHERE id = 'm-full';
             INSERT INTO mcp_audit (tool, args, disposition, reasons, job_id, grant_id) \
                 VALUES ('create_job', '{\"source\":\"job:full\"}', 'submitted', '[]', 'm-queued', 'g1');",
        )
        .unwrap();
        let pair: (Option<String>, Option<i64>) = conn
            .query_row("SELECT source_ensemble_job_id, source_conformer_index FROM jobs WHERE id = 'full'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(pair, (Some("src".into()), Some(3)), "the fixture holds a v15 re-opt pair");
        conn
    }

    /// The three lineage columns of every job, by id.
    fn job_sources(conn: &Connection) -> Vec<(String, Option<String>, Option<String>, Option<String>)> {
        let mut stmt = conn.prepare("SELECT id, source_ref, source_job_id, source_note FROM jobs ORDER BY id").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
    }

    /// v27 on a fresh database: the three columns in order after `mcp_target`, a new row has all three
    /// NULL, `source_job_id` is an FK to `jobs(id)` with **no** `ON DELETE` action (the v15 pattern:
    /// `delete_job_conn` nulls it), and the index exists.
    #[test]
    fn fresh_db_migrates_to_v27_with_the_lineage_columns() {
        let dir = std::env::temp_dir().join(format!("orcastudio-v27-fresh-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        assert!(SCHEMA_VERSION >= 27);
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let cols = column_names(&conn, "jobs");
        let at = cols.iter().position(|c| c == "mcp_target").unwrap();
        assert_eq!(&cols[at..at + 4], ["mcp_target", "source_ref", "source_job_id", "source_note"]);
        conn.execute("INSERT INTO jobs (id, title, input_content) VALUES ('n', 't', '! SP')", []).unwrap();
        assert_eq!(job_sources(&conn), vec![("n".into(), None, None, None)]);
        let fk: (String, String, String) = conn
            .query_row(
                "SELECT \"table\", \"to\", on_delete FROM pragma_foreign_key_list('jobs') WHERE \"from\" = 'source_job_id'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(fk, ("jobs".into(), "id".into(), "NO ACTION".into()));
        let index: String = conn
            .query_row("SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_jobs_source_job'", [], |r| r.get(0))
            .unwrap();
        assert!(index.contains("jobs(source_job_id)"), "{index}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Rule #9 on the v27 migration: every table of a real v26 database keeps every row and every
    /// value, column for column — the fully seeded `full` (with its v15 re-opt pair) among them — and
    /// every job is None: no ref is written by SQL (F5). NEGATIVE CONTROLS: an `UPDATE jobs SET
    /// title = ''` (or any write of an existing column) in the v27 arm → `ctl:v27_full_row` red; a SQL
    /// backfill of the v15 pair (`UPDATE jobs SET source_ref = 'job:' || source_ensemble_job_id ||
    /// '/goat:' || source_conformer_index WHERE …`) in the arm → `ctl:v27_no_backfill` red.
    #[test]
    fn migrate_v26_to_v27_keeps_every_row_and_backfills_nothing() {
        let conn = v26_db_with_lineage_material();
        let before = snapshot_tables(&conn, "");
        assert!(before.iter().any(|(t, _, rows)| t == "jobs" && rows.len() == 14), "the fixture has its 14 jobs");
        assert!(before.iter().any(|(t, _, rows)| t == "mcp_audit" && rows.len() == 2), "and its 2 audit rows");
        migrate(&conn).expect("v26 -> v27");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "[ctl:v27_full_row] {table}: no row changed");
        }
        let stamped: Vec<_> =
            job_sources(&conn).into_iter().filter(|(_, r, i, n)| r.is_some() || i.is_some() || n.is_some()).collect();
        assert_eq!(stamped, vec![], "[ctl:v27_no_backfill] every existing job is None");
        migrate(&conn).expect("v27 -> v27 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// NEGATIVE CONTROL for the guarded ALTERs (`ctl:v27_guard`): re-running the v27 arm over a
    /// database that already has the columns (the version set back to 26, nothing dropped) is a no-op,
    /// not a "duplicate column" error, and keeps a stored stamp. Make an ALTER unguarded → red.
    #[test]
    fn the_v27_arm_reruns_over_its_own_columns() {
        let conn = v26_db_with_lineage_material();
        migrate(&conn).expect("v26 -> v27");
        conn.execute("UPDATE jobs SET source_ref = 'job:full', source_job_id = 'full' WHERE id = 'm-queued'", []).unwrap();
        conn.execute("UPDATE settings SET value = '26' WHERE key = 'schema_version'", []).unwrap();
        let rerun = migrate(&conn);
        assert!(rerun.is_ok(), "[ctl:v27_guard] the v27 arm again, over its own columns: {rerun:?}");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let s: (Option<String>, Option<String>) = conn
            .query_row("SELECT source_ref, source_job_id FROM jobs WHERE id = 'm-queued'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(s, (Some("job:full".into()), Some("full".into())), "the re-run keeps a stored stamp");
    }

    /// The §1 guards, each with its violating row (ADR-031 §1: "a negative-control test writes each
    /// violating row and expects the write to fail"), by UPDATE (the backfill's write) and by INSERT
    /// (the job insert's): an id without a ref (`ctl:v27_check_id`), a note beside a ref
    /// (`ctl:v27_check_both`), a note over 500 **bytes** (`ctl:v27_check_bytes` — 251 two-byte letters
    /// are 251 characters but 502 bytes), and an id naming no job (`ctl:v27_fk`, SQLite 787). The three
    /// legal states pass, a 500-byte note included. NEGATIVE CONTROLS: drop each CHECK clause (or the
    /// `CAST(… AS BLOB)`, so `length` counts characters) from the arm → its line is red.
    #[test]
    fn the_v27_checks_reject_every_violating_row() {
        let conn = v26_db_with_lineage_material();
        migrate(&conn).unwrap();
        let set = |sql: &str| conn.execute(&format!("UPDATE jobs SET {sql} WHERE id = 'm-proposed'"), []);
        let insert = |cols: &str, vals: &str| {
            conn.execute(&format!("INSERT INTO jobs (id, title, input_content, {cols}) VALUES ('x', 't', '! SP', {vals})"), [])
        };
        assert!(set("source_job_id = 'full'").is_err(), "[ctl:v27_check_id] an id without a ref");
        assert!(insert("source_job_id", "'full'").is_err(), "[ctl:v27_check_id] the same by INSERT");
        assert!(set("source_ref = 'job:full', source_note = 'n'").is_err(), "[ctl:v27_check_both] a ref and a note");
        assert!(insert("source_ref, source_note", "'job:full', 'n'").is_err(), "[ctl:v27_check_both] by INSERT");
        let too_long = "ж".repeat(251);
        assert!(
            conn.execute("UPDATE jobs SET source_note = ?1 WHERE id = 'm-proposed'", [&too_long]).is_err(),
            "[ctl:v27_check_bytes] 251 characters, 502 bytes"
        );
        let fk = conn.execute("UPDATE jobs SET source_ref = 'job:gone', source_job_id = 'gone' WHERE id = 'm-proposed'", []);
        match fk {
            Err(rusqlite::Error::SqliteFailure(e, _)) => assert_eq!(e.extended_code, 787, "[ctl:v27_fk] {e:?}"),
            other => panic!("[ctl:v27_fk] an id naming no job must fail the FK: {other:?}"),
        }
        assert_eq!(job_sources(&conn).iter().filter(|(id, ..)| id == "x").count(), 0, "no violating row was inserted");

        // The three legal states (§1).
        set("source_ref = 'job:full/goat:3', source_job_id = 'full'").expect("Recorded");
        set("source_ref = NULL, source_job_id = NULL").expect("back to None");
        set("source_ref = 'smiles:CCO'").expect("Recorded with no id (a SMILES)");
        set("source_ref = NULL").unwrap();
        let at_bound = "ж".repeat(250);
        assert_eq!(at_bound.len(), 500);
        conn.execute("UPDATE jobs SET source_note = ?1 WHERE id = 'm-proposed'", [&at_bound]).expect("Unrecorded at 500 bytes");
        set("source_note = NULL").expect("None");
    }

    // --- v28: the run-time pair (ADR-024 o28, unit A10) -------------------------------------------

    /// A real v27 database the v28 arm has **never** run on (MED-1, as for v24–v27):
    /// [`v26_db_with_lineage_material`] migrated by `migrate_to(.., 27)`, with a lineage stamp, and the
    /// terminal jobs of the fixture given times and a job dir — the rows a migration that backfilled by
    /// SQL would fill.
    fn v27_db_with_terminal_jobs() -> Connection {
        let conn = v26_db_with_lineage_material();
        migrate_to(&conn, 27).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 27);
        assert!(!column_exists(&conn, "jobs", "run_clock").unwrap(), "the v28 arm never ran");
        conn.execute_batch(
            "UPDATE jobs SET source_ref = 'job:full', source_job_id = 'full' WHERE id = 'm-queued';
             UPDATE jobs SET started_at = '2026-12-11 08:00:00', completed_at = '2026-12-11 08:10:00', wall_time = 600.0, \
                 job_dir = '/data/jobs/' || id WHERE status = 'completed' AND remote_host IS NULL;",
        )
        .unwrap();
        conn
    }

    /// The three run-time columns of every job, by id.
    fn job_run_times(conn: &Connection) -> Vec<(String, Option<String>, Option<String>, Option<String>)> {
        let mut stmt = conn.prepare("SELECT id, run_started_at, run_ended_at, run_clock FROM jobs ORDER BY id").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
    }

    /// v28 on a fresh database: the three columns in order after `source_note`, a new row has all three
    /// NULL, and the CHECK sits on `run_clock`.
    #[test]
    fn fresh_db_migrates_to_v28_with_the_run_time_columns() {
        let dir = std::env::temp_dir().join(format!("orcastudio-v28-fresh-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        assert!(SCHEMA_VERSION >= 28);
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let cols = column_names(&conn, "jobs");
        let at = cols.iter().position(|c| c == "source_note").unwrap();
        assert_eq!(&cols[at..at + 4], ["source_note", "run_started_at", "run_ended_at", "run_clock"]);
        conn.execute("INSERT INTO jobs (id, title, input_content) VALUES ('n', 't', '! SP')", []).unwrap();
        assert_eq!(job_run_times(&conn), vec![("n".into(), None, None, None)]);
        let table: String = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'jobs'", [], |r| r.get(0)).unwrap();
        assert!(table.contains("run_clock TEXT CHECK ((run_clock IS NULL AND run_started_at IS NULL"), "{table}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Rule #9 on the v28 migration (o28 item 1: "the arm fills nothing"): every table of a real v27
    /// database keeps every row and every value, column for column — the lineage stamp and the terminal
    /// jobs with their times among them — and every job has all three run-time columns NULL.
    /// NEGATIVE CONTROLS: an `UPDATE jobs SET title = ''` in the v28 arm → `ctl:v28_full_row` red; a SQL
    /// backfill (`UPDATE jobs SET run_started_at = started_at, run_clock = 'laptop' WHERE started_at IS
    /// NOT NULL`) in the arm → `ctl:v28_no_backfill` red.
    #[test]
    fn migrate_v27_to_v28_keeps_every_row_and_fills_nothing() {
        let conn = v27_db_with_terminal_jobs();
        let before = snapshot_tables(&conn, "");
        let terminal: i64 = conn.query_row("SELECT COUNT(*) FROM jobs WHERE status = 'completed' AND started_at IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert!(terminal >= 1, "the fixture has a terminal job with times");
        migrate(&conn).expect("v27 -> v28");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "[ctl:v28_full_row] {table}: no row changed");
        }
        let filled: Vec<_> = job_run_times(&conn).into_iter().filter(|(_, s, e, c)| s.is_some() || e.is_some() || c.is_some()).collect();
        assert_eq!(filled, vec![], "[ctl:v28_no_backfill] every existing job has no pair");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        migrate(&conn).expect("v28 -> v28 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// NEGATIVE CONTROL for the guarded ALTERs (`ctl:v28_guard`): re-running the v28 arm over a database
    /// that already has the columns (the version set back to 27) is a no-op, not a "duplicate column"
    /// error, and keeps a stored pair. Make an ALTER unguarded → red.
    #[test]
    fn the_v28_arm_reruns_over_its_own_columns() {
        let conn = v27_db_with_terminal_jobs();
        migrate(&conn).expect("v27 -> v28");
        conn.execute("UPDATE jobs SET run_started_at = '2026-12-11 08:00:00', run_clock = 'laptop' WHERE id = 'full'", []).unwrap();
        conn.execute("UPDATE settings SET value = '27' WHERE key = 'schema_version'", []).unwrap();
        let rerun = migrate(&conn);
        assert!(rerun.is_ok(), "[ctl:v28_guard] the v28 arm again, over its own columns: {rerun:?}");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let kept = job_run_times(&conn).into_iter().find(|(id, ..)| id == "full").unwrap();
        assert_eq!(kept, ("full".into(), Some("2026-12-11 08:00:00".into()), None, Some("laptop".into())), "the re-run keeps a stored pair");
    }

    /// The v28 migration on a copy of a real v27 database (rule #9). Every table keeps every row and every
    /// value, column for column; every job has no pair; the integrity and FK checks pass. Run by hand on a
    /// scratch copy — this test migrates the file it is given:
    /// `ORCASTUDIO_V27_DB_COPY_FOR_V28=/scratch/orcastudio.db cargo test real_v27_db_copy_migrates_to_v28 -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V27_DB_COPY_FOR_V28 = a scratch copy of a real v27 orcastudio.db"]
    fn real_v27_db_copy_migrates_to_v28_without_touching_any_row() {
        let Ok(path) = std::env::var("ORCASTUDIO_V27_DB_COPY_FOR_V28") else {
            panic!("set ORCASTUDIO_V27_DB_COPY_FOR_V28 to a scratch copy of a v27 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 27, "the copy must be a v27 database");
        let before = snapshot_tables(&conn, "");
        migrate(&conn).expect("v27 -> v28 on the real copy");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: no row changed");
            eprintln!("{table}: {} rows, {} columns unchanged", rows.len(), cols.len());
        }
        let (jobs, filled): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COUNT(run_started_at) + COUNT(run_ended_at) + COUNT(run_clock) FROM jobs",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(filled, 0, "the arm fills nothing");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        let fk_violations: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk_violations, 0);
        eprintln!("v27 -> v28: {} tables unchanged; {jobs} jobs, all three run-time columns NULL; integrity {integrity}; 0 FK violations", before.len());
    }

    // --- v29: one automatic retry of a lost job (ADR-024 o29, unit A8) ------------------------------

    /// A real v28 database the v29 arm has **never** run on (MED-1, as for v24–v28):
    /// [`v27_db_with_terminal_jobs`] migrated by `migrate_to(.., 28)`, with a run-time pair stored and a
    /// remote `lost` job — the row a migration that backfilled retry links by SQL would touch.
    fn v28_db_with_a_lost_job() -> Connection {
        let conn = v27_db_with_terminal_jobs();
        migrate_to(&conn, 28).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 28);
        assert!(!column_exists(&conn, "jobs", "retry_of_job_id").unwrap(), "the v29 arm never ran");
        assert!(!column_exists(&conn, "server_profiles", "auto_retry_lost").unwrap(), "the v29 arm never ran");
        conn.execute_batch(
            "UPDATE jobs SET run_started_at = '2026-12-11 08:00:00', run_clock = 'laptop' WHERE id = 'full';
             UPDATE jobs SET status = 'lost', completed_at = '2026-12-11 09:00:00', \
                 error_message = 'Lost: the server restarted while the job ran' \
                 WHERE remote_host IS NOT NULL AND status = 'running';",
        )
        .unwrap();
        let lost: i64 = conn.query_row("SELECT COUNT(*) FROM jobs WHERE status = 'lost'", [], |r| r.get(0)).unwrap();
        assert!(lost >= 1, "the fixture holds a lost job");
        conn
    }

    /// The retry columns of every job and the switch of every profile, by id.
    fn retry_columns(conn: &Connection) -> (Vec<(String, Option<String>, i64)>, Vec<(String, i64)>) {
        let mut stmt = conn.prepare("SELECT id, retry_of_job_id, auto_retry FROM jobs ORDER BY id").unwrap();
        let jobs = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect();
        let mut stmt = conn.prepare("SELECT id, auto_retry_lost FROM server_profiles ORDER BY id").unwrap();
        let profiles = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
        (jobs, profiles)
    }

    /// v29 on a fresh database: the two `jobs` columns in order after `run_clock`, the profile switch
    /// last, their defaults on a new row (NULL, 0, 1), both CHECKs, and the unique partial index.
    #[test]
    fn fresh_db_migrates_to_v29_with_the_retry_columns() {
        let dir = std::env::temp_dir().join(format!("orcastudio-v29-fresh-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        assert!(SCHEMA_VERSION >= 29);
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let cols = column_names(&conn, "jobs");
        assert_eq!(&cols[cols.len() - 3..], ["run_clock", "retry_of_job_id", "auto_retry"]);
        assert_eq!(column_names(&conn, "server_profiles").last().map(String::as_str), Some("auto_retry_lost"));
        conn.execute("INSERT INTO jobs (id, title, input_content) VALUES ('n', 't', '! SP')", []).unwrap();
        conn.execute(
            "INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir) VALUES ('p', 'p', 'uni', '/opt/orca/orca', '/s')",
            [],
        )
        .unwrap();
        assert_eq!(retry_columns(&conn), (vec![("n".into(), None, 0)], vec![("p".into(), 1)]));
        assert!(conn.execute("UPDATE jobs SET auto_retry = 2 WHERE id = 'n'", []).is_err(), "auto_retry is 0 or 1");
        assert!(conn.execute("UPDATE jobs SET auto_retry = NULL WHERE id = 'n'", []).is_err(), "auto_retry is NOT NULL");
        assert!(conn.execute("UPDATE server_profiles SET auto_retry_lost = 2", []).is_err(), "auto_retry_lost is 0 or 1");
        let index: String = conn
            .query_row("SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'jobs_one_retry'", [], |r| r.get(0))
            .unwrap();
        assert!(index.contains("UNIQUE") && index.contains("WHERE retry_of_job_id IS NOT NULL"), "{index}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Rule #9 on the v29 migration (o29 item 1: "nothing filled"): every table of a real v28 database
    /// keeps every row and every value, column for column — the lost job and the stored run-time pair
    /// among them — and every job and profile reads the new columns' defaults only.
    /// NEGATIVE CONTROLS: an `UPDATE jobs SET title = ''` in the v29 arm → `ctl:v29_full_row` red; a SQL
    /// fill (`UPDATE jobs SET auto_retry = 1 WHERE status = 'lost'`) in the arm → `ctl:v29_no_fill` red.
    #[test]
    fn migrate_v28_to_v29_keeps_every_row_and_fills_nothing() {
        let conn = v28_db_with_a_lost_job();
        let before = snapshot_tables(&conn, "");
        migrate(&conn).expect("v28 -> v29");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "[ctl:v29_full_row] {table}: no row changed");
        }
        let (jobs, profiles) = retry_columns(&conn);
        assert!(!jobs.is_empty() && !profiles.is_empty());
        let filled: Vec<_> = jobs.iter().filter(|(_, of, flag)| of.is_some() || *flag != 0).collect();
        assert_eq!(filled, Vec::<&(String, Option<String>, i64)>::new(), "[ctl:v29_no_fill] no job is a retry");
        assert!(profiles.iter().all(|(_, on)| *on == 1), "[ctl:v29_no_fill] every profile keeps the default: {profiles:?}");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        migrate(&conn).expect("v29 -> v29 no-op");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// NEGATIVE CONTROL for the guarded ALTERs (`ctl:v29_guard`): re-running the v29 arm over a database
    /// that already has its columns and index (the version set back to 28) is a no-op, not a
    /// "duplicate column" error, and keeps stored values. Make an ALTER unguarded → red.
    #[test]
    fn the_v29_arm_reruns_over_its_own_columns() {
        let conn = v28_db_with_a_lost_job();
        migrate(&conn).expect("v28 -> v29");
        conn.execute_batch(
            "UPDATE jobs SET retry_of_job_id = 'full', auto_retry = 1 WHERE id = 'm-queued';
             UPDATE server_profiles SET auto_retry_lost = 0;
             UPDATE settings SET value = '28' WHERE key = 'schema_version';",
        )
        .unwrap();
        let rerun = migrate(&conn);
        assert!(rerun.is_ok(), "[ctl:v29_guard] the v29 arm again, over its own columns: {rerun:?}");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let (jobs, profiles) = retry_columns(&conn);
        assert!(jobs.contains(&("m-queued".into(), Some("full".into()), 1)), "the re-run keeps a stored link: {jobs:?}");
        assert!(profiles.iter().all(|(_, on)| *on == 0), "the re-run keeps a stored switch: {profiles:?}");
    }

    /// o29 item 1 (F3): `jobs_one_retry` refuses a second row naming the same original, whatever the
    /// code above it does, and admits any number of rows naming none. NEGATIVE CONTROL
    /// (`ctl:v29_one_retry`): drop the `CREATE UNIQUE INDEX` from the v29 arm → the second insert passes
    /// → red.
    #[test]
    fn a_job_is_retried_at_most_once_by_the_index() {
        let conn = v28_db_with_a_lost_job();
        migrate(&conn).unwrap();
        let insert = |id: &str, of: Option<&str>| {
            conn.execute(
                "INSERT INTO jobs (id, title, input_content, retry_of_job_id, auto_retry) VALUES (?1, 't', '! SP', ?2, ?3)",
                rusqlite::params![id, of, i64::from(of.is_some())],
            )
        };
        insert("r1", Some("full")).expect("the first retry of `full`");
        let second = insert("r2", Some("full"));
        match second {
            Err(rusqlite::Error::SqliteFailure(e, _)) => assert_eq!(e.extended_code, 2067, "[ctl:v29_one_retry] {e:?}"),
            other => panic!("[ctl:v29_one_retry] a second retry of one job must fail the unique index: {other:?}"),
        }
        insert("n1", None).expect("no link");
        insert("n2", None).expect("no link, twice: the index is partial");
        insert("r3", Some("gone")).expect("no FK: a link may name a job that is gone");
    }

    /// The v29 migration on a copy of a real v28 database (rule #9). Every table keeps every row and every
    /// value, column for column; every job reads `retry_of_job_id` NULL and `auto_retry` 0, every profile
    /// `auto_retry_lost` 1; the integrity and FK checks pass. Run by hand on a scratch copy — this test
    /// migrates the file it is given:
    /// `ORCASTUDIO_V28_DB_COPY_FOR_V29=/scratch/orcastudio.db cargo test real_v28_db_copy_migrates_to_v29 -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V28_DB_COPY_FOR_V29 = a scratch copy of a real v28 orcastudio.db"]
    fn real_v28_db_copy_migrates_to_v29_without_touching_any_row() {
        let Ok(path) = std::env::var("ORCASTUDIO_V28_DB_COPY_FOR_V29") else {
            panic!("set ORCASTUDIO_V28_DB_COPY_FOR_V29 to a scratch copy of a v28 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 28, "the copy must be a v28 database");
        let before = snapshot_tables(&conn, "");
        migrate(&conn).expect("v28 -> v29 on the real copy");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: no row changed");
            eprintln!("{table}: {} rows, {} columns unchanged", rows.len(), cols.len());
        }
        let (jobs, filled): (i64, i64) = conn
            .query_row("SELECT COUNT(*), COUNT(retry_of_job_id) + SUM(auto_retry) FROM jobs", [], |r| {
                Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0)))
            })
            .unwrap();
        assert_eq!(filled, 0, "the arm fills nothing");
        let off: i64 = conn.query_row("SELECT COUNT(*) FROM server_profiles WHERE auto_retry_lost <> 1", [], |r| r.get(0)).unwrap();
        assert_eq!(off, 0, "every profile keeps the default");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        let fk_violations: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk_violations, 0);
        eprintln!("v28 -> v29: {} tables unchanged; {jobs} jobs, no retry link; integrity {integrity}; 0 FK violations", before.len());
    }

    // --- v30: stable SI codes (ADR-021 B12 amendment, item 2) ---------------------------------------

    /// A real v29 database the v30 arm has **never** run on (MED-1, as for v24–v29):
    /// [`v28_db_with_a_lost_job`] migrated by `migrate_to(.., 29)`, with a retry link stored — every
    /// kind of row the earlier arms made, for the full-row compare.
    fn v29_db_with_a_retry() -> Connection {
        let conn = v28_db_with_a_lost_job();
        migrate_to(&conn, 29).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 29);
        assert!(!column_exists(&conn, "si_codes", "job_id").unwrap(), "the v30 arm never ran");
        conn.execute("UPDATE jobs SET retry_of_job_id = 'full', auto_retry = 1 WHERE id = 'm-queued'", []).unwrap();
        conn
    }

    /// Every schema object as `(type, name)`, sorted.
    fn schema_objects(conn: &Connection) -> std::collections::BTreeSet<(String, String)> {
        let mut stmt = conn.prepare("SELECT type, name FROM sqlite_master").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    }

    /// The objects the v30 arm creates, and nothing else: the table, the two indexes SQLite makes for
    /// its PRIMARY KEY and UNIQUE, and the three triggers.
    fn v30_objects() -> std::collections::BTreeSet<(String, String)> {
        [
            ("table", "si_codes"),
            ("index", "sqlite_autoindex_si_codes_1"),
            ("index", "sqlite_autoindex_si_codes_2"),
            ("trigger", "si_codes_no_conflict"),
            ("trigger", "si_codes_no_delete"),
            ("trigger", "si_codes_no_update"),
        ]
        .into_iter()
        .map(|(t, n)| (t.to_string(), n.to_string()))
        .collect()
    }

    /// Every `si_codes` row as `(job_id, prefix, number, source)`, by job id.
    fn si_rows(conn: &Connection) -> Vec<(String, String, i64, String)> {
        let mut stmt = conn.prepare("SELECT job_id, prefix, number, source FROM si_codes ORDER BY job_id").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
    }

    /// A fresh in-memory database at the current version holding one code, `j1` = `E1-001`.
    fn db_with_one_code() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES ('j1', 'E1', 1, datetime('now'), 'seed')",
            [],
        )
        .expect("a plain insert into an empty table passes");
        conn
    }

    /// v30 on a fresh database: the table with its five columns, the three triggers, nothing filled.
    #[test]
    fn fresh_db_migrates_to_v30_with_the_si_codes_table() {
        let dir = std::env::temp_dir().join(format!("orcastudio-v30-fresh-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).unwrap();
        assert_eq!(SCHEMA_VERSION, 30);
        assert_eq!(current_version(&conn).unwrap(), 30);
        assert_eq!(column_names(&conn, "si_codes"), ["job_id", "prefix", "number", "assigned_at", "source"]);
        let objects = schema_objects(&conn);
        assert!(v30_objects().is_subset(&objects), "{objects:?}");
        assert_eq!(si_rows(&conn), vec![]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Rule #9 on the v30 migration (item 2: "create the table and triggers only, fill nothing"): every
    /// table of a real v29 database keeps every row and every value, column for column; the arm adds
    /// exactly the v30 objects; `si_codes` is empty; a second run, and a re-run of the arm itself (the
    /// version set back to 29), change nothing. NEGATIVE CONTROLS: an `UPDATE jobs SET title = ''` in
    /// the v30 arm → `ctl:v30_full_row` red; a `CREATE INDEX` on `jobs` in the arm → `ctl:v30_objects`
    /// red; an `INSERT INTO si_codes … SELECT … FROM jobs` in the arm → `ctl:v30_fills_nothing` red.
    #[test]
    fn migrate_v29_to_v30_keeps_every_row_and_creates_only_si_codes() {
        let conn = v29_db_with_a_retry();
        let before = snapshot_tables(&conn, "");
        let objects_before = schema_objects(&conn);
        migrate(&conn).expect("v29 -> v30");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "[ctl:v30_full_row] {table}: no row changed");
        }
        let added: std::collections::BTreeSet<_> = schema_objects(&conn).difference(&objects_before).cloned().collect();
        assert_eq!(added, v30_objects(), "[ctl:v30_objects] the arm creates the table and its triggers, nothing else");
        assert!(schema_objects(&conn).is_superset(&objects_before), "[ctl:v30_objects] the arm drops nothing");
        assert_eq!(si_rows(&conn), vec![], "[ctl:v30_fills_nothing] no code is assigned by the migration");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");

        let after = schema_objects(&conn);
        migrate(&conn).expect("v30 -> v30 no-op");
        conn.execute("UPDATE settings SET value = '29' WHERE key = 'schema_version'", []).unwrap();
        migrate(&conn).expect("the v30 arm again, over its own table and triggers");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(schema_objects(&conn), after, "re-running creates nothing new");
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: still unchanged after the re-runs");
        }
    }

    /// The v30 migration on a copy of a real v29 database (rule #9). Every table keeps every row and every
    /// value, column for column; the arm adds exactly the v30 objects; `si_codes` is empty; the integrity
    /// and FK checks pass. Run by hand on a scratch copy — this test migrates the file it is given:
    /// `ORCASTUDIO_V29_DB_COPY_FOR_V30=/scratch/orcastudio.db cargo test real_v29_db_copy_migrates_to_v30 -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V29_DB_COPY_FOR_V30 = a scratch copy of a real v29 orcastudio.db"]
    fn real_v29_db_copy_migrates_to_v30_without_touching_any_row() {
        let Ok(path) = std::env::var("ORCASTUDIO_V29_DB_COPY_FOR_V30") else {
            panic!("set ORCASTUDIO_V29_DB_COPY_FOR_V30 to a scratch copy of a v29 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 29, "the copy must be a v29 database");
        let before = snapshot_tables(&conn, "");
        let objects_before = schema_objects(&conn);
        migrate(&conn).expect("v29 -> v30 on the real copy");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: no row changed");
            eprintln!("{table}: {} rows, {} columns unchanged", rows.len(), cols.len());
        }
        let added: std::collections::BTreeSet<_> = schema_objects(&conn).difference(&objects_before).cloned().collect();
        assert_eq!(added, v30_objects());
        assert_eq!(si_rows(&conn), vec![], "the arm fills nothing");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        let fk_violations: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk_violations, 0);
        eprintln!("v29 -> v30: {} tables unchanged; si_codes created empty with 3 triggers; integrity {integrity}; 0 FK violations", before.len());
    }

    /// Item 2: `si_codes` is insert-only **by the database**. An UPDATE of any column and a DELETE abort
    /// with the trigger's message and leave the row as it was. NEGATIVE CONTROLS: drop
    /// `si_codes_no_update` from `SI_CODES_V30_DDL` → `ctl:si_no_update` red; drop `si_codes_no_delete`
    /// → `ctl:si_no_delete` red.
    #[test]
    fn si_codes_refuses_update_and_delete() {
        let conn = db_with_one_code();
        let rows = si_rows(&conn);
        for sql in [
            "UPDATE si_codes SET number = 2 WHERE job_id = 'j1'",
            "UPDATE si_codes SET job_id = 'j2'",
            "UPDATE OR REPLACE si_codes SET prefix = 'E2'",
        ] {
            let err = conn.execute(sql, []).expect_err(&format!("[ctl:si_no_update] {sql} must abort"));
            assert!(err.to_string().contains("si_codes is insert-only"), "[ctl:si_no_update] {sql}: {err}");
            assert_eq!(si_rows(&conn), rows, "{sql} changed nothing");
        }
        for sql in ["DELETE FROM si_codes WHERE job_id = 'j1'", "DELETE FROM si_codes"] {
            let err = conn.execute(sql, []).expect_err(&format!("[ctl:si_no_delete] {sql} must abort"));
            assert!(err.to_string().contains("si_codes is insert-only"), "[ctl:si_no_delete] {sql}: {err}");
            assert_eq!(si_rows(&conn), rows, "{sql} changed nothing");
        }
    }

    /// Item 2: every conflict-clause form aborts — on the same code for another job, and on another code
    /// for the same job — with the conflict trigger's message, the table unchanged; a plain insert of a
    /// new job and a new code still passes. NEGATIVE CONTROL: drop `si_codes_no_conflict` from
    /// `SI_CODES_V30_DDL` → `ctl:si_conflict_trigger` red (the `REPLACE` forms then replace silently,
    /// which [`si_codes_conflict_trigger_is_what_stops_replace`] measures in-suite).
    #[test]
    fn si_codes_refuses_every_conflict_clause_form() {
        let conn = db_with_one_code();
        let rows = si_rows(&conn);
        let clashes = [("j2", 1), ("j1", 2), ("j1", 1)]; // same code, same job, both
        for form in ["INSERT OR REPLACE INTO", "REPLACE INTO", "INSERT OR IGNORE INTO", "INSERT OR ABORT INTO", "INSERT INTO"] {
            for (job, number) in clashes {
                let sql = format!(
                    "{form} si_codes (job_id, prefix, number, assigned_at, source) VALUES ('{job}', 'E1', {number}, datetime('now'), 'export')"
                );
                let err = conn.execute(&sql, []).expect_err(&format!("[ctl:si_conflict_trigger] {sql} must abort"));
                assert!(
                    err.to_string().contains("si_codes conflict: job or code already assigned"),
                    "[ctl:si_conflict_trigger] {sql}: {err}"
                );
                assert_eq!(si_rows(&conn), rows, "[ctl:si_conflict_trigger] {sql} changed nothing");
            }
        }
        let upsert = "INSERT INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES ('j2', 'E1', 1, datetime('now'), 'export') \
                      ON CONFLICT DO NOTHING";
        let err = conn.execute(upsert, []).expect_err("[ctl:si_conflict_trigger] an upsert aborts too");
        assert!(
            err.to_string().contains("si_codes conflict: job or code already assigned"),
            "[ctl:si_conflict_trigger] the upsert is stopped by the trigger, not by another error: {err}"
        );
        assert_eq!(si_rows(&conn), rows);
        conn.execute(
            "INSERT INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES ('j2', 'E1', 2, datetime('now'), 'export')",
            [],
        )
        .expect("a plain insert of a new job and a new code passes");
        assert_eq!(si_rows(&conn).len(), 2);
    }

    /// Rule #10 on the bundled SQLite, the reason for the third trigger: with `si_codes_no_conflict`
    /// dropped (the update and delete triggers kept), `INSERT OR REPLACE` **silently replaces** the row
    /// holding the code — the delete trigger does not fire for a REPLACE resolution — and `INSERT OR
    /// IGNORE` returns 0 rows with no error. So the refusals of
    /// [`si_codes_refuses_every_conflict_clause_form`] are the trigger's, not the UNIQUE constraint's.
    #[test]
    fn si_codes_conflict_trigger_is_what_stops_replace() {
        let conn = db_with_one_code();
        conn.execute_batch("DROP TRIGGER si_codes_no_conflict;").unwrap();
        let ignored = conn
            .execute(
                "INSERT OR IGNORE INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES ('j2', 'E1', 1, datetime('now'), 'export')",
                [],
            )
            .expect("OR IGNORE is silent without the trigger");
        assert_eq!(ignored, 0);
        conn.execute(
            "INSERT OR REPLACE INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES ('j2', 'E1', 1, datetime('now'), 'export')",
            [],
        )
        .expect("OR REPLACE passes without the trigger");
        assert_eq!(si_rows(&conn), vec![("j2".into(), "E1".into(), 1, "export".into())], "j1's cited code was re-issued to j2");
    }

    /// Item 2's CHECKs and NOT NULLs: a prefix that is lower-case, empty, too long or not `[A-Z0-9]`; a
    /// number 0, negative, fractional, too large or text; a NULL job_id; a source other than
    /// `export`/`seed`; a NULL `assigned_at` — each refused, the table unchanged. NEGATIVE CONTROLS:
    /// drop the `prefix NOT GLOB` term → `ctl:si_check` red at `e1`; drop the `typeof(number)` term →
    /// red at `1.5`; drop `NOT NULL` from `job_id` → red at the NULL job.
    #[test]
    fn si_codes_checks_refuse_every_bad_value() {
        let conn = db_with_one_code();
        let rows = si_rows(&conn);
        let bad = [
            ("prefix e1", "'j9', 'e1', 5, datetime('now'), 'export'"),
            ("empty prefix", "'j9', '', 5, datetime('now'), 'export'"),
            ("9-char prefix", "'j9', 'E12345678', 5, datetime('now'), 'export'"),
            ("prefix with -", "'j9', 'E-1', 5, datetime('now'), 'export'"),
            ("Cyrillic prefix", "'j9', 'Е1', 5, datetime('now'), 'export'"),
            ("number 0", "'j9', 'E1', 0, datetime('now'), 'export'"),
            ("number -1", "'j9', 'E1', -1, datetime('now'), 'export'"),
            ("number 1.5", "'j9', 'E1', 1.5, datetime('now'), 'export'"),
            ("number 1e9", "'j9', 'E1', 1000000000, datetime('now'), 'export'"),
            ("number text", "'j9', 'E1', 'seven', datetime('now'), 'export'"),
            ("NULL job_id", "NULL, 'E1', 5, datetime('now'), 'export'"),
            ("source x", "'j9', 'E1', 5, datetime('now'), 'x'"),
            ("NULL assigned_at", "'j9', 'E1', 5, NULL, 'export'"),
        ];
        for (what, values) in bad {
            let sql = format!("INSERT INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES ({values})");
            assert!(conn.execute(&sql, []).is_err(), "[ctl:si_check] {what} must be refused");
            assert_eq!(si_rows(&conn), rows, "{what}: nothing written");
        }
        conn.execute(
            "INSERT INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES ('j9', 'E12345A', 999999999, datetime('now'), 'export')",
            [],
        )
        .expect("the widest legal prefix and number pass");
    }

    /// The v27 migration on a copy of a real v26 database (rule #9). Every table keeps every row and
    /// every value, column for column; every job is None (no SQL backfill, F5); the integrity and FK
    /// checks pass. Run by hand on a scratch copy — this test migrates the file it is given:
    /// `ORCASTUDIO_V26_DB_COPY=/scratch/orcastudio.db cargo test real_v26_db_copy -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V26_DB_COPY = a scratch copy of a real v26 orcastudio.db"]
    fn real_v26_db_copy_migrates_to_v27_without_touching_any_row() {
        let Ok(path) = std::env::var("ORCASTUDIO_V26_DB_COPY") else {
            panic!("set ORCASTUDIO_V26_DB_COPY to a scratch copy of a v26 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 26, "the copy must be a v26 database");
        let before = snapshot_tables(&conn, "");
        migrate(&conn).expect("v26 -> v27 on the real copy");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: no row changed");
            eprintln!("{table}: {} rows, {} columns unchanged", rows.len(), cols.len());
        }
        let (jobs, stamped): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COUNT(source_ref) + COUNT(source_job_id) + COUNT(source_note) FROM jobs",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stamped, 0, "no backfill: every job is None");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        let fk_violations: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk_violations, 0);
        eprintln!(
            "v26 -> v27: {} tables unchanged; {jobs} jobs, all three source columns NULL; integrity {integrity}; 0 FK violations",
            before.len()
        );
    }

    /// The v24 migration on a copy of a real v23 database (rule #9 on the one place a migration can
    /// lose data). Every v23 table keeps every row and every value, column for column; every job is
    /// the user's and uncharged; the integrity and FK checks pass. Run by hand on a scratch copy —
    /// this test migrates the file it is given:
    /// `ORCASTUDIO_V23_DB_COPY=/scratch/orcastudio.db cargo test real_v23_db_copy -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V23_DB_COPY = a scratch copy of a real v23 orcastudio.db"]
    fn real_v23_db_copy_migrates_to_v24_without_touching_any_row() {
        let Ok(path) = std::env::var("ORCASTUDIO_V23_DB_COPY") else {
            panic!("set ORCASTUDIO_V23_DB_COPY to a scratch copy of a v23 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 23, "the copy must be a v23 database");
        let before = snapshot_v23_tables(&conn);
        migrate(&conn).expect("v23 -> v24 on the real copy");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        for (table, cols, rows) in &before {
            assert_eq!(&full_rows(&conn, table, cols), rows, "{table}: no row changed");
            eprintln!("{table}: {} rows, {} columns unchanged", rows.len(), cols.len());
        }
        let (user, other): (i64, i64) = conn
            .query_row(
                "SELECT SUM(origin = 'user' AND mcp_reasons IS NULL AND grant_id IS NULL AND mcp_state IS NULL), \
                        SUM(NOT (origin = 'user' AND mcp_reasons IS NULL AND grant_id IS NULL AND mcp_state IS NULL)) FROM jobs",
                [],
                |r| Ok((r.get::<_, Option<i64>>(0)?.unwrap_or(0), r.get::<_, Option<i64>>(1)?.unwrap_or(0))),
            )
            .unwrap();
        assert_eq!(other, 0, "every existing job is the user's, uncharged");
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        let fk_violations: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk_violations, 0);
        eprintln!("v23 -> v24: {} tables unchanged; {user} jobs origin='user'; integrity {integrity}; 0 FK violations", before.len());
    }

    /// The migration on a copy of a real v20 database (rule #9). Run by hand on a scratch copy:
    /// `ORCASTUDIO_V20_DB_COPY=/scratch/orcastudio.db cargo test real_v20_db_copy -- --ignored`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V20_DB_COPY = a scratch copy of a real v20 orcastudio.db"]
    fn real_v20_db_copy_migrates_to_v21_without_touching_jobs() {
        let Ok(path) = std::env::var("ORCASTUDIO_V20_DB_COPY") else {
            panic!("set ORCASTUDIO_V20_DB_COPY to a scratch copy of a v20 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 20, "the copy must be a v20 database");
        let before = all_jobs(&conn);
        migrate(&conn).expect("v20 -> v21 on the real copy");
        // `migrate` runs every arm forward, so the copy lands on the current version.
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(all_jobs(&conn), before, "no job row changed");
        let remote = before.iter().filter(|(_, _, host)| host.is_some()).count();
        eprintln!("migrated {} jobs ({remote} remote)", before.len());
    }

    /// The migration on a copy of a real v19 database (rule #9 on the one place a migration can
    /// lose data). Run by hand: copy the user's DB into a scratch dir first — this test migrates
    /// the file it is given — and pass its path:
    /// `ORCASTUDIO_V19_DB_COPY=/scratch/orcastudio.db cargo test real_v19_db_copy -- --ignored`.
    #[test]
    #[ignore = "needs ORCASTUDIO_V19_DB_COPY = a scratch copy of a real v19 orcastudio.db"]
    fn real_v19_db_copy_migrates_to_v20_without_touching_jobs() {
        let Ok(path) = std::env::var("ORCASTUDIO_V19_DB_COPY") else {
            panic!("set ORCASTUDIO_V19_DB_COPY to a scratch copy of a v19 database");
        };
        let conn = Connection::open(&path).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 19, "the copy must be a v19 database");
        let snapshot = |conn: &Connection| -> Vec<(String, String, Option<String>, Option<f64>)> {
            let mut stmt = conn
                .prepare("SELECT id, status, job_dir, energy FROM jobs ORDER BY id")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        let before = snapshot(&conn);
        migrate(&conn).expect("v19 -> v20 on the real copy");
        // `migrate` runs every arm forward, so the copy lands on the current version.
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(snapshot(&conn), before, "no job row changed");
        let remote: i64 = conn
            .query_row("SELECT COUNT(*) FROM jobs WHERE remote_host IS NOT NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remote, 0, "every existing job stays local");
        eprintln!("migrated {} jobs", before.len());
    }

    fn job_still_exists(conn: &Connection, id: &str) -> bool {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM jobs WHERE id = ?1",
                rusqlite::params![id],
                |r| r.get(0),
            )
            .unwrap();
        count == 1
    }

    /// FTS5 build-gate. NOT a migration and NOT a table the app ships — a tripwire
    /// for a future `rusqlite` / `libsqlite3-sys` bump. Measured: `libsqlite3-sys`
    /// 0.30.1 under `build_bundled` compiles the SQLite 3.46.0 amalgamation with
    /// `-DSQLITE_ENABLE_FTS5` UNCONDITIONALLY, so FTS5 + `porter`/`unicode61`
    /// tokenizers + `snippet()` + `bm25()` all work today. Phase 4's manual index
    /// (ADR-013) stands on exactly this. If a future upgrade ever stops carrying
    /// FTS5 in the build, this fails HERE, up front, instead of deep in Phase 4.
    #[test]
    fn fts5_is_available_with_ranking_and_snippet() {
        let conn = Connection::open_in_memory().unwrap();

        // A virtual table with two columns and the porter+unicode61 tokenizer.
        // The CREATE itself is the first half of the gate: it only compiles if the
        // linked SQLite carries the FTS5 module.
        conn.execute_batch(
            "CREATE VIRTUAL TABLE docs USING fts5(
                 title, body, tokenize = 'porter unicode61'
             );
             INSERT INTO docs (title, body) VALUES
                ('RIJCOSX', 'The RIJ-COSX approximation accelerates hybrid DFT calculations.'),
                ('CPCM',    'The conductor-like polarizable continuum model describes implicit solvation.'),
                ('Geometry','Geometry optimization searches for a stationary point on the surface.');",
        )
        .expect("CREATE VIRTUAL TABLE ... USING fts5 must compile — the build carries FTS5");

        // MATCH + snippet(): snippet wraps the hit in the given delimiters. Column
        // index 1 = body (0-based). 'solvation' lives in the CPCM row's body.
        let snippet: String = conn
            .query_row(
                "SELECT snippet(docs, 1, '[', ']', '…', 8)
                 FROM docs WHERE docs MATCH 'solvation'",
                [],
                |r| r.get(0),
            )
            .expect("MATCH should find the CPCM row");
        assert!(
            snippet.contains("[solvation]"),
            "snippet() should mark the matched term: got {snippet:?}"
        );

        // porter stemming is live: a query for 'accelerate' matches stored
        // 'accelerates' (both stem to the same root).
        let stemmed: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM docs WHERE docs MATCH 'accelerate'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stemmed, 1, "porter tokenizer should stem 'accelerates' → 'accelerate'");

        // Ranking. Add a short, high-term-frequency row so it must outrank the
        // single-mention 'Geometry' row on the query 'geometry'.
        conn.execute(
            "INSERT INTO docs (title, body) VALUES
                ('Opt', 'geometry geometry geometry geometry geometry')",
            [],
        )
        .unwrap();

        let mut stmt = conn
            .prepare(
                "SELECT title, bm25(docs) FROM docs
                 WHERE docs MATCH 'geometry' ORDER BY bm25(docs)",
            )
            .unwrap();
        let ranked: Vec<(String, f64)> = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();

        assert_eq!(ranked.len(), 2, "two rows mention 'geometry'");

        // The counter-intuitive core, and why this is a test not a comment:
        // SQLite's bm25() returns NEGATIVE scores where MORE negative = MORE
        // relevant. So `ORDER BY bm25(docs)` WITHOUT `DESC` (ascending) puts the
        // best match first. The high-frequency 'Opt' row must lead.
        assert_eq!(ranked[0].0, "Opt", "more mentions ⇒ more relevant ⇒ first under ascending bm25");
        assert!(ranked[0].1 < 0.0, "bm25 scores are negative: {}", ranked[0].1);
        assert!(
            ranked[0].1 < ranked[1].1,
            "ascending order = most relevant first: {} should be < {}",
            ranked[0].1,
            ranked[1].1,
        );
    }
}
