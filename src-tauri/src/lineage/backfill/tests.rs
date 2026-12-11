//! Tests for the startup backfill (ADR-031 §7, unit L2): the writer's guards, the re-opt part against
//! the real GOAT ensemble (`goat/c6a2c1b4`, two members) through the check a new create runs, the MCP
//! part over audit rows written by the real writers (`append_audit_conn`, `create_job::audit_args`,
//! `RECONCILIATION_ARGS`), an `Err` row, and a second run.

use rusqlite::params;

use super::{
    backfill_on_startup, backfill_on_startup_with, backfill_sources_conn, write_backfilled_stamp_conn, BackfillReport, McpCounts, ReoptCounts,
    LINEAGE_BACKFILL_KEY,
};
use crate::lineage::tests::{copy_files, fixtures, frames, input_of, job, Geometry};
use crate::lineage::{LineageRef, SourceStamp};
use crate::mcp::audit::{append_audit_conn, AuditDisposition, AuditEntry, CREATE_JOB};
use crate::mcp::create_job::{audit_args, CreateJobArgs};
use crate::mcp::steps::RECONCILIATION_ARGS;
use crate::mcp::test_db::TestDb;

const REOPT: &str = "! r2SCAN-3c Opt TightSCF\n";

/// The three lineage columns of a job.
fn sources(db: &TestDb, id: &str) -> (Option<String>, Option<String>, Option<String>) {
    db.conn
        .query_row("SELECT source_ref, source_job_id, source_note FROM jobs WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap()
}

fn recorded(source_ref: &str, id: Option<&str>) -> (Option<String>, Option<String>, Option<String>) {
    (Some(source_ref.into()), id.map(str::to_string), None)
}

const NONE: (Option<String>, Option<String>, Option<String>) = (None, None, None);

/// A completed GOAT job `id` holding the real ensemble; its two members.
fn goat_job(db: &TestDb, id: &str) -> Vec<Geometry> {
    let src = fixtures().join("goat/c6a2c1b4");
    let dir = job(db, id, "completed", &std::fs::read_to_string(src.join("input.inp")).unwrap(), None);
    copy_files(&src, &dir);
    let members = frames(&dir.join("input.finalensemble.xyz"));
    assert_eq!(members.len(), 2);
    members
}

/// A re-opt child as a pre-L3 create left it: the v15 pair and its own input, no stamp.
fn reopt_child(db: &TestDb, id: &str, ensemble: &str, index: i64, member: &Geometry) {
    db.conn
        .execute(
            "INSERT INTO jobs (id, title, input_content, source_ensemble_job_id, source_conformer_index) \
             VALUES (?1, 't', ?2, ?3, ?4)",
            params![id, input_of(REOPT, member), ensemble, index],
        )
        .unwrap();
}

/// An MCP job row (a PROPOSED draft) with no stamp.
fn mcp_job(db: &TestDb, id: &str) {
    db.conn
        .execute("INSERT INTO jobs (id, title, input_content, origin) VALUES (?1, 't', '! SP', 'mcp')", [id])
        .unwrap();
}

/// One `create_job` audit row through the real writer.
fn audit(db: &TestDb, job_id: &str, disposition: Option<AuditDisposition>, args: &str) {
    append_audit_conn(
        &db.conn,
        &AuditEntry { tool: CREATE_JOB, args, disposition, reasons: &[], job_id: Some(job_id), grant_id: None },
    )
    .unwrap();
}

/// The args `create_job` writes for `source`, through the real `audit_args`.
fn args_for(source: &str) -> String {
    audit_args(&CreateJobArgs {
        header: "! r2SCAN-3c Opt".into(),
        source: source.into(),
        target: "local".into(),
        group_id: None,
        title: None,
    })
}

/// Every column of every job, in rowid order (the "nothing changed" of a second run).
fn all_jobs(db: &TestDb) -> Vec<Vec<rusqlite::types::Value>> {
    let n: usize = db.conn.query_row("SELECT COUNT(*) FROM pragma_table_info('jobs')", [], |r| r.get(0)).unwrap();
    let mut stmt = db.conn.prepare("SELECT * FROM jobs ORDER BY rowid").unwrap();
    stmt.query_map([], |r| (0..n).map(|i| r.get(i)).collect()).unwrap().map(Result::unwrap).collect()
}

// ───────────────────────────── the writer ─────────────────────────────

/// `write_backfilled_stamp_conn` writes only a checked Recorded, only into an unstamped row
/// (idempotent, never a rewrite), recomputes the id from the ref and writes it only if that job
/// exists. NEGATIVE CONTROLS (verifier LOW-1 of L1, `ctl:columns_canonical`, `ctl:columns_id`): drop
/// the `parse_canonical` check or the `source_job_id ≠ f(ref)` check from `SourceStamp::columns` →
/// the hand-built Recorded lines are red. `ctl:backfill_writer_unstamped`: drop the `IS NULL` guards
/// from the UPDATE → the rewrite line is red.
#[test]
fn the_backfill_writer_takes_only_a_checked_recorded_stamp() {
    let db = TestDb::new("backfill-writer");
    db.job("src", "completed", None);
    db.job("child", "draft", None);
    let internal = |r: Result<bool, crate::error::AppError>| matches!(r, Err(crate::error::AppError::Internal(_)));

    assert!(internal(write_backfilled_stamp_conn(&db.conn, "child", &SourceStamp::None)), "never None");
    assert!(internal(write_backfilled_stamp_conn(&db.conn, "child", &SourceStamp::unrecorded("x"))), "never Unrecorded");
    let hand_built = |source_ref: &str, id: Option<&str>| SourceStamp::Recorded {
        source_ref: source_ref.into(),
        source_job_id: id.map(str::to_string),
    };
    assert!(
        internal(write_backfilled_stamp_conn(&db.conn, "child", &hand_built("job:src/scan:007", Some("src")))),
        "[ctl:columns_canonical] a ref that is not canonical"
    );
    assert!(
        internal(write_backfilled_stamp_conn(&db.conn, "child", &hand_built("job:src", Some("child")))),
        "[ctl:columns_id] an id that is not the ref's"
    );
    assert!(
        internal(write_backfilled_stamp_conn(&db.conn, "child", &hand_built("smiles:CCO", Some("src")))),
        "[ctl:columns_id] an id on a ref that names none"
    );
    assert!(internal(write_backfilled_stamp_conn(&db.conn, "child", &hand_built("job:child", None))), "its own source");
    assert_eq!(sources(&db, "child"), NONE, "nothing was written by a refusal");

    // A hand-built Recorded that IS canonical, with the id left out: the writer recomputes it.
    assert!(write_backfilled_stamp_conn(&db.conn, "child", &hand_built("job:src/goat:1", None)).unwrap());
    assert_eq!(sources(&db, "child"), recorded("job:src/goat:1", Some("src")), "the id is f(ref), recomputed");
    let other = SourceStamp::recorded(&LineageRef::parse_canonical("job:src").unwrap()).unwrap();
    assert!(!write_backfilled_stamp_conn(&db.conn, "child", &other).unwrap(), "[ctl:backfill_writer_unstamped] a stamped row is not rewritten");
    assert_eq!(sources(&db, "child"), recorded("job:src/goat:1", Some("src")), "[ctl:backfill_writer_unstamped]");

    // A source that does not exist: the ref is kept, the id is NULL (§6), never a 787.
    db.job("orphan", "draft", None);
    let gone = SourceStamp::recorded(&LineageRef::parse_canonical("job:gone/neb:ts").unwrap()).unwrap();
    assert!(write_backfilled_stamp_conn(&db.conn, "orphan", &gone).unwrap());
    assert_eq!(sources(&db, "orphan"), recorded("job:gone/neb:ts", None));
}

// ───────────────────────────── the pass ─────────────────────────────

/// Everything the pass meets: re-opt children of every kind, MCP jobs of every kind, and the GOAT
/// and source jobs they name.
fn db_for_the_pass() -> TestDb {
    let db = TestDb::new("backfill-pass");
    let members = goat_job(&db, "goat");
    // An ensemble job whose id has a space: it resolves (the id is a row key) and matches, and the
    // canonical round-trip of `job:goat x/goat:0` then fails — `stamp_for`'s one `Err`.
    goat_job(&db, "goat x");
    // A GOAT job whose directory is gone (a remote-only or cleaned-up job).
    goat_job(&db, "goat-nodir");
    std::fs::remove_dir_all(db.dir.join("jobs").join("goat-nodir")).unwrap();

    // Re-opt children, the Err row first: the pass must go on past it.
    reopt_child(&db, "c-err", "goat x", 0, &members[0]);
    reopt_child(&db, "c-match", "goat", 1, &members[1]);
    reopt_child(&db, "c-plus1", "goat", 0, &members[1]);
    reopt_child(&db, "c-neg", "goat", -1, &members[0]);
    reopt_child(&db, "c-nodir", "goat-nodir", 0, &members[0]);

    // MCP jobs.
    use AuditDisposition::{Proposed, Submitted};
    mcp_job(&db, "m-stepc");
    audit(&db, "m-stepc", Some(Submitted), &args_for("job:goat"));
    audit(&db, "m-stepc", Some(Proposed), &args_for("job:c-match")); // step C's row, made to differ
    mcp_job(&db, "m-deleted");
    db.job("src-del", "completed", None);
    audit(&db, "m-deleted", Some(Proposed), &args_for("job:src-del/scan:2"));
    crate::commands::jobs::delete_job_conn(&db.conn, "src-del").unwrap();
    mcp_job(&db, "m-smiles");
    audit(&db, "m-smiles", Some(Proposed), &args_for("smiles:CCO"));
    mcp_job(&db, "m-recon-after");
    audit(&db, "m-recon-after", Some(Submitted), &args_for("job:goat/goat:0"));
    audit(&db, "m-recon-after", Some(Proposed), RECONCILIATION_ARGS);
    mcp_job(&db, "m-recon-only");
    audit(&db, "m-recon-only", Some(Proposed), RECONCILIATION_ARGS);
    mcp_job(&db, "m-notjson");
    let huge = serde_json::json!({ "source": "job:goat", "header": "x".repeat(9000) }).to_string();
    audit(&db, "m-notjson", Some(Proposed), &huge); // the audit cuts it: `…[cut]`, not JSON
    mcp_job(&db, "m-unparsable");
    audit(&db, "m-unparsable", Some(Proposed), &args_for("nonsense:1"));
    mcp_job(&db, "m-clipped");
    let smiles = format!("C{}", "\\C".repeat(400)); // 801 bytes raw, 1201 escaped: `clip` cuts it
    let clipped = args_for(&format!("smiles:{smiles}"));
    assert!(clipped.contains('…'), "the audit's clip cut the source: {}", &clipped[..80]);
    audit(&db, "m-clipped", Some(Proposed), &clipped);
    mcp_job(&db, "m-nulldisp");
    audit(&db, "m-nulldisp", None, &args_for("job:goat")); // a kept-charge outcome row: not looked at
    mcp_job(&db, "m-nulldisp-first");
    audit(&db, "m-nulldisp-first", None, &args_for("job:c-match")); // lower id, but not a disposition
    audit(&db, "m-nulldisp-first", Some(Submitted), &args_for("job:goat"));
    audit(&db, "no-such-job", Some(Proposed), &args_for("job:goat")); // the job was deleted: not looked at
    db
}

const FIRST_RUN: BackfillReport = BackfillReport {
    completed: true,
    reopt: ReoptCounts { recorded: 1, unreadable: 2, non_match: 1, errors: 1 },
    mcp: McpCounts { recorded: 5, source_deleted: 1, not_json: 1, no_source: 1, unparsable: 2, errors: 0 },
};

/// The re-opt part (F5): a child whose input is its own member is Recorded; member ± 1 (`c-plus1`),
/// a missing directory (`c-nodir`) and a negative index (`c-neg`) stay None, as does the `Err` row
/// (`c-err`) — counted, and the pass goes on to the rows after it. NEGATIVE CONTROLS: write the
/// stamp `stamp_for` returns whatever it is (`ctl:backfill_only_recorded`) → `c-plus1` / `c-nodir`
/// gain a note and are red; stop the pass at the first `Err` (`ctl:backfill_err_continues`, `?`
/// instead of the count) → `c-match` stays None and the counts are red.
#[test]
fn the_reopt_part_records_only_a_checked_member() {
    let db = db_for_the_pass();
    let report = backfill_sources_conn(&db.conn);
    assert_eq!(report.reopt, FIRST_RUN.reopt, "[ctl:backfill_err_continues] the re-opt counts");
    assert_eq!(sources(&db, "c-match"), recorded("job:goat/goat:1", Some("goat")));
    for id in ["c-err", "c-plus1", "c-neg", "c-nodir"] {
        assert_eq!(sources(&db, id), NONE, "[ctl:backfill_only_recorded] {id} stays None, with no note");
    }
    assert!(report.completed);
}

/// The MCP part: step A's row is chosen over step C's (`m-stepc` — the two rows differ in `source`,
/// so the choice is visible), the reconciliation row has no `source` (`m-recon-after` takes step A's,
/// `m-recon-only` stays None), a deleted source keeps its ref with a NULL id (`m-deleted`), a SMILES
/// has no id, and not-JSON args, an unparsable source and a source the audit's `clip` cut are counted
/// and stay None. A NULL-disposition row and a row of a deleted job are not looked at. NEGATIVE
/// CONTROLS: `ORDER BY id DESC` in `backfill_one_mcp` (`ctl:backfill_lowest_id`) → `m-stepc` records
/// `job:c-match` → red; write `source_job_id` as `f(ref)` without the existence subselect
/// (`ctl:backfill_deleted_source`) → `m-deleted` fails with 787 → its line and the counts are red;
/// drop the disposition filter from the listing or from the per-job rows (`ctl:backfill_disposition`)
/// → `m-nulldisp` is Recorded, or `m-nulldisp-first` records its outcome row's `job:c-match` → red.
#[test]
fn the_mcp_part_restores_step_a_source() {
    let db = db_for_the_pass();
    let report = backfill_sources_conn(&db.conn);
    assert_eq!(sources(&db, "m-stepc"), recorded("job:goat", Some("goat")), "[ctl:backfill_lowest_id] step A's row");
    assert_eq!(sources(&db, "m-deleted"), recorded("job:src-del/scan:2", None), "[ctl:backfill_deleted_source]");
    assert_eq!(sources(&db, "m-smiles"), recorded("smiles:CCO", None));
    assert_eq!(sources(&db, "m-recon-after"), recorded("job:goat/goat:0", Some("goat")));
    for id in ["m-recon-only", "m-notjson", "m-unparsable", "m-clipped"] {
        assert_eq!(sources(&db, id), NONE, "{id} stays None");
    }
    assert_eq!(sources(&db, "m-nulldisp"), NONE, "[ctl:backfill_disposition] a NULL-disposition row is not read");
    assert_eq!(
        sources(&db, "m-nulldisp-first"),
        recorded("job:goat", Some("goat")),
        "[ctl:backfill_disposition] the lowest-id row WITH a disposition, not the lower outcome row"
    );
    assert_eq!(report.mcp, FIRST_RUN.mcp, "the MCP counts");
    let integrity: i64 = db.conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
    assert_eq!(integrity, 0, "no dangling id");
}

/// The whole pass's counts, and a second run changes nothing: every Recorded row is already stamped,
/// the rest are re-checked and stay None, and every column of every job is as the first run left it.
/// NEGATIVE CONTROL (`ctl:backfill_idempotent`): drop the `IS NULL` guards from the listing queries
/// and the writer → the second run re-records and its counts are red.
#[test]
fn a_second_run_changes_nothing() {
    let db = db_for_the_pass();
    assert_eq!(backfill_sources_conn(&db.conn), FIRST_RUN);
    let after_first = all_jobs(&db);
    let second = backfill_sources_conn(&db.conn);
    assert_eq!(
        second,
        BackfillReport {
            completed: true,
            reopt: ReoptCounts { recorded: 0, ..FIRST_RUN.reopt },
            mcp: McpCounts { recorded: 0, source_deleted: 0, ..FIRST_RUN.mcp },
        },
        "[ctl:backfill_idempotent]"
    );
    assert_eq!(all_jobs(&db), after_first, "no column of any job changed");
}

/// A listing that cannot run (no `mcp_audit` table) is logged, the other part still runs, and the
/// run is not `completed` — so L3 does not set the marker.
#[test]
fn a_part_that_cannot_list_its_rows_leaves_the_run_incomplete() {
    let db = TestDb::new("backfill-nolist");
    let members = goat_job(&db, "goat");
    reopt_child(&db, "c-match", "goat", 0, &members[0]);
    db.conn.execute_batch("DROP TABLE mcp_audit;").unwrap();
    let report = backfill_sources_conn(&db.conn);
    assert!(!report.completed);
    assert_eq!(report.reopt.recorded, 1, "the re-opt part ran");
    assert_eq!(sources(&db, "c-match"), recorded("job:goat/goat:0", Some("goat")));
}

// ───────────────────────────── the startup gate (L3 Part B) ─────────────────────────────

/// The marker as stored: `None` while unset.
fn marker(db: &TestDb) -> Option<String> {
    db.conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [LINEAGE_BACKFILL_KEY], |r| r.get(0))
        .map(Some)
        .or_else(|e| if matches!(e, rusqlite::Error::QueryReturnedNoRows) { Ok(None) } else { Err(e) })
        .unwrap()
}

/// The startup gate (§7): the first start runs the pass and, the run having completed, sets the
/// marker; the second start runs nothing — a re-opt child and an MCP job left unstamped after the
/// first start stay None, which the pass itself would have stamped. NEGATIVE CONTROL
/// (`ctl:startup_marker_gates`): drop the `Ok(()) => return None` arm in `backfill_on_startup` →
/// the second start runs the pass and stamps both → red.
#[test]
fn the_marker_gates_a_second_start() {
    let db = db_for_the_pass();
    assert_eq!(marker(&db), None);
    assert_eq!(backfill_on_startup(&db.conn), Some(FIRST_RUN), "the first start runs the pass");
    assert_eq!(marker(&db).as_deref(), Some("completed"), "a completed run sets the marker");

    // Rows the pass would stamp, made after the first start.
    let members = frames(&db.dir.join("jobs/goat/input.finalensemble.xyz"));
    reopt_child(&db, "c-late", "goat", 0, &members[0]);
    mcp_job(&db, "m-late");
    audit(&db, "m-late", Some(AuditDisposition::Proposed), &args_for("job:goat"));
    let before = all_jobs(&db);
    assert_eq!(backfill_on_startup(&db.conn), None, "[ctl:startup_marker_gates] the second start runs nothing");
    assert_eq!(sources(&db, "c-late"), NONE, "[ctl:startup_marker_gates] c-late");
    assert_eq!(sources(&db, "m-late"), NONE, "[ctl:startup_marker_gates] m-late");
    assert_eq!(all_jobs(&db), before, "no column of any job changed");
    // The pass itself would have stamped both: the gate, not the rows, is what stopped it.
    assert_eq!(backfill_sources_conn(&db.conn).reopt.recorded, 1);
    assert_eq!(sources(&db, "c-late"), recorded("job:goat/goat:0", Some("goat")));
    assert_eq!(sources(&db, "m-late"), recorded("job:goat", Some("goat")));
}

/// A run that did not complete (the MCP part cannot list its rows) leaves the marker unset, so the
/// next start runs the pass again — and once the run completes, the marker is set. The rows the
/// incomplete run stamped stay stamped. NEGATIVE CONTROL (`ctl:startup_marker_only_completed`): set
/// the marker whatever `report.completed` says → red at the first assertion on the marker.
#[test]
fn an_incomplete_run_leaves_the_marker_unset() {
    let db = TestDb::new("backfill-startup-incomplete");
    let members = goat_job(&db, "goat");
    reopt_child(&db, "c-match", "goat", 0, &members[0]);
    db.conn.execute_batch("ALTER TABLE mcp_audit RENAME TO mcp_audit_away;").unwrap();
    let report = backfill_on_startup(&db.conn).expect("no marker: the pass runs");
    assert!(!report.completed);
    assert_eq!(marker(&db), None, "[ctl:startup_marker_only_completed] an incomplete run sets no marker");
    assert_eq!(sources(&db, "c-match"), recorded("job:goat/goat:0", Some("goat")), "the part that ran wrote its stamp");

    // The next start runs it again; now it completes and is marked.
    db.conn.execute_batch("ALTER TABLE mcp_audit_away RENAME TO mcp_audit;").unwrap();
    let report = backfill_on_startup(&db.conn).expect("still no marker: the pass runs again");
    assert!(report.completed);
    assert_eq!(report.reopt.recorded, 0, "the stamped child is not re-recorded");
    assert_eq!(marker(&db).as_deref(), Some("completed"));
    assert_eq!(backfill_on_startup(&db.conn), None);
}

/// L3 verifier MED: a panic inside the pass never reaches setup. The injected pass stamps one row (a
/// real, committed write), opens a transaction, writes inside it and panics. The gate returns `None`
/// without unwinding, the marker stays unset, the transaction is rolled back (its write is gone, the
/// committed stamp stays), and the connection is usable — `app.manage`'s next step, and the next
/// start, which runs the real pass to completion and marks it. NEGATIVE CONTROL
/// (`ctl:startup_panic_contained`): call `pass(conn)` without `catch_unwind` → the panic escapes this
/// test → red; drop the `ROLLBACK` → "[ctl:startup_panic_contained] the open transaction is rolled back".
#[test]
fn a_panic_in_the_pass_is_contained_and_leaves_the_db_usable() {
    let db = TestDb::new("backfill-startup-panic");
    let members = goat_job(&db, "goat");
    reopt_child(&db, "c-match", "goat", 0, &members[0]);
    reopt_child(&db, "c-txn", "goat", 1, &members[1]);
    let got = backfill_on_startup_with(&db.conn, |conn| {
        let stamp = SourceStamp::recorded(&LineageRef::parse_canonical("job:goat/goat:0").unwrap()).unwrap();
        assert!(write_backfilled_stamp_conn(conn, "c-match", &stamp).unwrap());
        conn.execute_batch("BEGIN").unwrap();
        let inside = SourceStamp::recorded(&LineageRef::parse_canonical("job:goat/goat:1").unwrap()).unwrap();
        assert!(write_backfilled_stamp_conn(conn, "c-txn", &inside).unwrap());
        panic!("a parser panicked on a third-party file");
    });
    assert_eq!(got, None, "[ctl:startup_panic_contained] a panicked pass reports nothing");
    assert_eq!(marker(&db), None, "[ctl:startup_panic_contained] a panicked pass sets no marker");
    assert!(db.conn.is_autocommit(), "[ctl:startup_panic_contained] the open transaction is rolled back");
    assert_eq!(sources(&db, "c-txn"), NONE, "[ctl:startup_panic_contained] the write inside it is gone");
    assert_eq!(sources(&db, "c-match"), recorded("job:goat/goat:0", Some("goat")), "the committed stamp stays");
    let ok: String = db.conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(ok, "ok");

    // The next start: the real pass runs, completes and is marked.
    let report = backfill_on_startup(&db.conn).expect("no marker: the pass runs again");
    assert!(report.completed);
    assert_eq!(sources(&db, "c-txn"), recorded("job:goat/goat:1", Some("goat")));
    assert_eq!(marker(&db).as_deref(), Some("completed"));
}

/// The startup gate on a copy of the real database, as the app runs it: `init_db` (the migration to
/// the current schema) on a scratch directory holding the copy, then the gate twice — the first start
/// runs and completes (the counts printed for the record), the second runs nothing and changes no job;
/// FK and integrity checks pass. It writes the copy it is given. Run by hand:
/// `ORCASTUDIO_DB_COPY_DIR=/scratch/dir cargo test real_db_copy_startup_gate -- --ignored --nocapture`
/// with `/scratch/dir/orcastudio.db` a copy.
#[test]
#[ignore = "needs ORCASTUDIO_DB_COPY_DIR = a scratch dir holding a copy of a real orcastudio.db"]
fn real_db_copy_startup_gate_runs_once() {
    let Ok(dir) = std::env::var("ORCASTUDIO_DB_COPY_DIR") else {
        panic!("set ORCASTUDIO_DB_COPY_DIR to a scratch dir holding a copy of orcastudio.db");
    };
    let dir = std::path::PathBuf::from(dir);
    assert!(dir.join("orcastudio.db").is_file(), "no orcastudio.db in {}", dir.display());
    let conn = crate::db::init_db(&dir).unwrap();
    let marked = |conn: &rusqlite::Connection| -> Option<String> {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [LINEAGE_BACKFILL_KEY], |r| r.get(0)).ok()
    };
    assert_eq!(marked(&conn), None, "use a copy the gate has not run on");
    let first = backfill_on_startup(&conn).expect("the first start runs the pass");
    eprintln!("first start: {first:?}");
    assert!(first.completed, "the pass completes on the real database");
    assert_eq!(marked(&conn).as_deref(), Some("completed"));
    let snapshot = |conn: &rusqlite::Connection| -> Vec<(String, Option<String>, Option<String>, Option<String>)> {
        let mut stmt = conn.prepare("SELECT id, source_ref, source_job_id, source_note FROM jobs ORDER BY rowid").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
    };
    let after_first = snapshot(&conn);
    assert_eq!(backfill_on_startup(&conn), None, "the second start runs nothing");
    assert_eq!(snapshot(&conn), after_first);
    let fk: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
    assert_eq!(fk, 0);
    let ok: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(ok, "ok");
}

/// The pass on a copy of a real v27 database (a migrated scratch copy; it writes the file it is
/// given): it finishes, a second run records nothing and changes no job, and the FK and integrity
/// checks pass. The counts are printed for the record. Run by hand:
/// `ORCASTUDIO_V27_DB_COPY=/scratch/orcastudio.db cargo test real_v27_db_copy_backfill -- --ignored --nocapture`.
#[test]
#[ignore = "needs ORCASTUDIO_V27_DB_COPY = a scratch copy of a real v27 orcastudio.db"]
fn real_v27_db_copy_backfill_finishes_and_is_idempotent() {
    let Ok(path) = std::env::var("ORCASTUDIO_V27_DB_COPY") else {
        panic!("set ORCASTUDIO_V27_DB_COPY to a scratch copy of a v27 database");
    };
    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: String = conn.query_row("SELECT value FROM settings WHERE key = 'schema_version'", [], |r| r.get(0)).unwrap();
    assert_eq!(version, "27", "the copy must be a v27 database");
    let first = backfill_sources_conn(&conn);
    eprintln!("first run: {first:?}");
    assert!(first.completed);
    let jobs = |conn: &rusqlite::Connection| -> Vec<(String, Option<String>, Option<String>, Option<String>)> {
        let mut stmt = conn.prepare("SELECT id, source_ref, source_job_id, source_note FROM jobs ORDER BY rowid").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
    };
    let after_first = jobs(&conn);
    let second = backfill_sources_conn(&conn);
    eprintln!("second run: {second:?}");
    assert_eq!((second.reopt.recorded, second.mcp.recorded), (0, 0));
    assert_eq!(jobs(&conn), after_first);
    let notes = after_first.iter().filter(|(_, _, _, n)| n.is_some()).count();
    assert_eq!(notes, 0, "the pass never writes a note");
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(integrity, "ok");
    let fk: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
    assert_eq!(fk, 0);
}
