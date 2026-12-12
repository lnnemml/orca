//! Tests for the run-times backfill (ADR-024 o28 item 5): what it writes for each kind of old job, that
//! a second run writes nothing, the marker (set after a completed run, also with zero rows), and the
//! two panic containments (a row, the whole pass).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use super::*;
use crate::mcp::test_db::TestDb;

/// 2026-12-11 08:00:00 UTC.
const T0: i64 = 1_796_976_000;

fn at(epoch: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(epoch as u64) + Duration::from_millis(400)
}

fn started_bytes(epoch: i64) -> String {
    format!("pid=7\npgid=7\nsid=7\nboot_id=0f6e3c1a-5b7d-4c2e-9a8b-1d2e3f4a5b6c\nstarttime=9\nstarted_at={epoch}\n")
}

fn dir_of(db: &TestDb, id: &str) -> PathBuf {
    let dir = db.dir.join("jobs").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn exit_code(dir: &Path, t: SystemTime) {
    let path = dir.join(".exit_code");
    std::fs::write(&path, "0\n").unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(t).unwrap();
}

/// One old job as it sits in the database before v28's writers: terminal, no pair.
struct Old<'a> {
    id: &'a str,
    status: &'a str,
    remote: bool,
    started_at: Option<&'a str>,
    completed_at: Option<&'a str>,
    wall_time: Option<f64>,
}

fn insert(conn: &Connection, dir: &Path, j: &Old) {
    let host = j.remote.then_some("uni");
    let rdir = j.remote.then(|| format!("/r/jobs/{}", j.id));
    let sock = j.remote.then_some("/r/tsp/slot0.sock");
    conn.execute(
        "INSERT INTO jobs (id, title, input_content, status, job_dir, started_at, completed_at, wall_time, \
                           remote_host, remote_job_dir, remote_socket) \
         VALUES (?1, 't', '! SP', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        rusqlite::params![j.id, j.status, dir.to_str().unwrap(), j.started_at, j.completed_at, j.wall_time, host, rdir, sock],
    )
    .unwrap();
}

type Pair = (Option<String>, Option<String>, Option<String>);

fn pairs(conn: &Connection) -> Vec<(String, Pair)> {
    let mut stmt = conn.prepare("SELECT id, run_started_at, run_ended_at, run_clock FROM jobs ORDER BY id").unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))).unwrap().map(Result::unwrap).collect()
}

fn pair_of(conn: &Connection, id: &str) -> Pair {
    pairs(conn).into_iter().find(|(i, _)| i == id).map(|(_, p)| p).unwrap()
}

fn t(conn: &Connection, epoch: i64) -> String {
    conn.query_row("SELECT datetime(?1, 'unixepoch')", [epoch], |r| r.get(0)).unwrap()
}

fn marker(conn: &Connection) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [RUN_TIMES_BACKFILL_KEY], |r| r.get(0)).ok()
}

/// One job of every kind the pass meets, with its laptop job dir:
/// - `local-done`: a local completed job with its laptop-written `.exit_code` → both ends, `laptop`;
/// - `remote-parsed`: a remote parsed job, `.started` + `.exit_code` fetched, `wall_time` stored, and an
///   `output.out` whose `TOTAL RUN TIME` disagrees by an hour — the stored value is the cross-check → both;
/// - `remote-ran-cancelled`: `.started` only (cancelled while ORCA ran) → the start alone;
/// - `remote-queued-cancelled`: no `.started` → no pair;
/// - `remote-lost`: `.started` only → the start alone;
/// - `remote-mismatch`: an end 10 s off its stored `wall_time` → the start, end withheld;
/// - `local-never`: a local failed job that never started → no pair;
/// - `running`: not terminal → not listed;
/// - `paired`: already has a pair → not listed, kept.
fn world(db: &TestDb) {
    let c = &db.conn;
    let d = dir_of(db, "local-done");
    insert(c, &d, &Old { id: "local-done", status: "completed", remote: false, started_at: Some("2026-12-11 08:00:00"), completed_at: Some("2026-12-11 08:10:00"), wall_time: Some(599.6) });
    exit_code(&d, at(T0 + 600));

    let d = dir_of(db, "remote-parsed");
    insert(c, &d, &Old { id: "remote-parsed", status: "parsed", remote: true, started_at: None, completed_at: Some("2026-12-12 00:00:00"), wall_time: Some(3_600.2) });
    std::fs::write(d.join(".started"), started_bytes(T0 + 144)).unwrap();
    exit_code(&d, at(T0 + 144 + 3_600));
    std::fs::write(d.join("output.out"), "TOTAL RUN TIME: 0 days 2 hours 0 minutes 0 seconds 0 msec\n").unwrap();

    for (id, status) in [("remote-ran-cancelled", "cancelled"), ("remote-lost", "lost")] {
        let d = dir_of(db, id);
        insert(c, &d, &Old { id, status, remote: true, started_at: Some("2026-12-11 09:00:00"), completed_at: Some("2026-12-11 10:00:00"), wall_time: None });
        std::fs::write(d.join(".started"), started_bytes(T0)).unwrap();
    }
    let d = dir_of(db, "remote-queued-cancelled");
    insert(c, &d, &Old { id: "remote-queued-cancelled", status: "cancelled", remote: true, started_at: None, completed_at: Some("2026-12-11 10:00:00"), wall_time: None });

    let d = dir_of(db, "remote-mismatch");
    insert(c, &d, &Old { id: "remote-mismatch", status: "failed", remote: true, started_at: None, completed_at: Some("2026-12-11 10:00:00"), wall_time: Some(100.0) });
    std::fs::write(d.join(".started"), started_bytes(T0)).unwrap();
    exit_code(&d, at(T0 + 110));

    let d = dir_of(db, "local-never");
    insert(c, &d, &Old { id: "local-never", status: "failed", remote: false, started_at: None, completed_at: Some("2026-12-11 10:00:00"), wall_time: None });

    let d = dir_of(db, "running");
    insert(c, &d, &Old { id: "running", status: "running", remote: true, started_at: Some("2026-12-11 09:00:00"), completed_at: None, wall_time: None });
    std::fs::write(d.join(".started"), started_bytes(T0)).unwrap();

    let d = dir_of(db, "paired");
    insert(c, &d, &Old { id: "paired", status: "completed", remote: false, started_at: Some("2026-12-11 08:00:00"), completed_at: Some("2026-12-11 08:00:05"), wall_time: None });
    c.execute("UPDATE jobs SET run_started_at = '2026-12-11 07:00:00', run_clock = 'laptop' WHERE id = 'paired'", []).unwrap();
}

/// The pass writes each kind as o28 item 2 says, counts each, and commits. A second run lists only
/// the rows with no pair and writes nothing. NEGATIVE CONTROL (`ctl:backfill_idempotent`): drop
/// `AND run_clock IS NULL` from the listing → the first run already lists (and rewrites) the kept
/// `paired` row → red.
#[test]
fn the_pass_writes_each_kind_once_and_a_second_run_writes_nothing() {
    let db = TestDb::new("run-times-backfill");
    world(&db);
    let first = backfill_run_times_conn(&db.conn);
    assert_eq!(
        first,
        RunTimesBackfillReport { completed: true, listed: 7, both: 2, start_only: 2, end_withheld: 1, no_pair: 2, failed: 0 },
        "[ctl:backfill_idempotent] the stored pair and the running job are not listed"
    );
    let c = &db.conn;
    assert_eq!(pair_of(c, "local-done"), (Some(t(c, T0)), Some(t(c, T0 + 600)), Some("laptop".into())));
    assert_eq!(pair_of(c, "remote-parsed"), (Some(t(c, T0 + 144)), Some(t(c, T0 + 144 + 3_600)), Some("server".into())), "the stored wall_time is the cross-check");
    assert_eq!(pair_of(c, "remote-ran-cancelled"), (Some(t(c, T0)), None, Some("server".into())));
    assert_eq!(pair_of(c, "remote-lost"), (Some(t(c, T0)), None, Some("server".into())));
    assert_eq!(pair_of(c, "remote-mismatch"), (Some(t(c, T0)), None, Some("server".into())), "the end withheld, the start kept");
    assert_eq!(pair_of(c, "remote-queued-cancelled"), (None, None, None));
    assert_eq!(pair_of(c, "local-never"), (None, None, None));
    assert_eq!(pair_of(c, "running"), (None, None, None), "a running job is not touched");
    assert_eq!(pair_of(c, "paired"), (Some("2026-12-11 07:00:00".into()), None, Some("laptop".into())), "a stored pair is kept");
    let status: Vec<(String, String)> = {
        let mut stmt = c.prepare("SELECT id, status FROM jobs ORDER BY id").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    };

    let after_first = pairs(c);
    let second = backfill_run_times_conn(c);
    assert_eq!(
        (second.listed, second.both, second.start_only, second.end_withheld, second.no_pair),
        (2, 0, 0, 0, 2),
        "[ctl:backfill_idempotent] only the two rows with no pair are listed again, and nothing is written: {second:?}"
    );
    assert_eq!(pairs(c), after_first, "[ctl:backfill_idempotent] the second run changed nothing");
    let status_after: Vec<(String, String)> = {
        let mut stmt = c.prepare("SELECT id, status FROM jobs ORDER BY id").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(status_after, status, "the pass writes no status");
}

/// The marker: set after a completed run, so the next start runs nothing; set **also when no row
/// needed a write**. NEGATIVE CONTROL (`ctl:backfill_zero_marker`): set the marker only when
/// `listed > 0` → the empty database is never marked → red.
#[test]
fn the_marker_is_set_after_a_completed_run_even_with_zero_rows() {
    let empty = TestDb::new("run-times-backfill-empty");
    let report = run_times_backfill_on_startup(&empty.conn).expect("the pass runs");
    assert_eq!(report, RunTimesBackfillReport { completed: true, ..Default::default() });
    assert_eq!(marker(&empty.conn).as_deref(), Some("completed"), "[ctl:backfill_zero_marker] zero rows still set the marker");
    assert_eq!(run_times_backfill_on_startup(&empty.conn), None, "marked: the pass does not run again");

    let db = TestDb::new("run-times-backfill-marker");
    world(&db);
    assert!(run_times_backfill_on_startup(&db.conn).is_some_and(|r| r.completed && r.both == 2));
    assert_eq!(marker(&db.conn).as_deref(), Some("completed"));
    db.conn.execute("UPDATE jobs SET run_started_at = NULL, run_ended_at = NULL, run_clock = NULL", []).unwrap();
    assert_eq!(run_times_backfill_on_startup(&db.conn), None, "marked: nothing runs, even with rows to fill");
    assert!(pairs(&db.conn).iter().all(|(_, p)| *p == (None, None, None)));
}

/// A panicking row is contained: counted as failed, left as it was, the pass goes on, writes the
/// others, completes and is marked. NEGATIVE CONTROL (`ctl:backfill_row_panic`): drop the row's
/// `catch_unwind` in `backfill_with` → the panic ends the test → red.
#[test]
fn a_panicking_row_is_contained_and_counted() {
    let db = TestDb::new("run-times-backfill-row-panic");
    world(&db);
    let report = backfill_with(&db.conn, |conn, id| {
        if id == "local-done" {
            panic!("a row that cannot be read");
        }
        super::super::record_run_times_checked(conn, id)
    });
    assert_eq!(report.failed, 1, "[ctl:backfill_row_panic] {report:?}");
    assert!(report.completed && report.both == 1 && report.listed == 7, "{report:?}");
    assert_eq!(pair_of(&db.conn, "local-done"), (None, None, None));
    assert_eq!(pair_of(&db.conn, "remote-parsed").2.as_deref(), Some("server"));
    assert!(db.conn.is_autocommit(), "the pass's transaction is closed");
}

/// A panic that escapes the pass (the whole pass under `catch_unwind`, the L3 precedent) leaves the
/// marker unset, rolls back the pass's open transaction (the rows written before it) and returns
/// `None`; setup gets a usable connection. NEGATIVE CONTROLS: drop the `catch_unwind`
/// (`ctl:backfill_pass_panic`) → the test panics; drop the ROLLBACK (`ctl:backfill_rollback`) → the
/// connection is left inside a transaction → red.
#[test]
fn a_panic_in_the_pass_is_contained_and_rolled_back() {
    let db = TestDb::new("run-times-backfill-pass-panic");
    world(&db);
    let report = run_times_backfill_on_startup_with(&db.conn, |conn| {
        conn.execute_batch("BEGIN").unwrap();
        conn.execute("UPDATE jobs SET run_started_at = '2026-12-11 08:00:00', run_clock = 'laptop' WHERE id = 'local-done'", []).unwrap();
        panic!("the pass broke");
    });
    assert_eq!(report, None, "[ctl:backfill_pass_panic]");
    assert!(db.conn.is_autocommit(), "[ctl:backfill_rollback] the open transaction was rolled back");
    assert_eq!(pair_of(&db.conn, "local-done"), (None, None, None), "[ctl:backfill_rollback] the partial write is gone");
    assert_eq!(marker(&db.conn), None, "a panicked run is not marked");
    assert!(run_times_backfill_on_startup(&db.conn).is_some_and(|r| r.completed), "the next start runs it again");
}

/// The pass on a copy of a real v28 database (a migrated scratch copy; it writes the file it is
/// given): it finishes, a second run writes nothing, the counts are printed for the record (o28 item
/// 5's expectation: ~601 remote starts with 597 ends, ~97 local starts with 95 ends). Run by hand:
/// `ORCASTUDIO_V28_DB_COPY=/scratch/orcastudio.db cargo test real_v28_db_copy_run_times -- --ignored --nocapture`.
#[test]
#[ignore = "needs ORCASTUDIO_V28_DB_COPY = a scratch copy of a real orcastudio.db migrated to v28"]
fn real_v28_db_copy_run_times_backfill_finishes_and_is_idempotent() {
    let Ok(path) = std::env::var("ORCASTUDIO_V28_DB_COPY") else {
        panic!("set ORCASTUDIO_V28_DB_COPY to a scratch copy of a v28 database");
    };
    let conn = Connection::open(&path).unwrap();
    let version: String = conn.query_row("SELECT value FROM settings WHERE key = 'schema_version'", [], |r| r.get(0)).unwrap();
    assert_eq!(version, "28", "the copy must be a v28 database");
    let first = backfill_run_times_conn(&conn);
    eprintln!("first run: {first:?}");
    assert!(first.completed);
    let after = pairs(&conn);
    let second = backfill_run_times_conn(&conn);
    eprintln!("second run: {second:?}");
    assert_eq!((second.both, second.start_only, second.end_withheld), (0, 0, 0));
    assert_eq!(pairs(&conn), after);
    let by_clock: Vec<(Option<String>, i64, i64)> = {
        let mut stmt = conn.prepare("SELECT run_clock, COUNT(*), COUNT(run_ended_at) FROM jobs GROUP BY run_clock").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
    };
    eprintln!("pairs by clock (clock, rows, with an end): {by_clock:?}");
    let ok: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(ok, "ok");
}

/// o28 item 5's place in setup (a source pin: no `AppHandle` harness exists, as in
/// `mcp::server::wiring_tests`): in `lib.rs`'s code (comments left out), `reconcile_on_startup(&conn)`
/// comes first — its terminal writes record their own pairs, and a job it finalises is then not left
/// for a later start — then the run-times pass, then `app.manage(DbState(…))`, so the pass runs on the
/// setup connection before any poller can. Each call appears exactly once. NEGATIVE CONTROL
/// (`ctl:startup_order`): move the pass above `reconcile_on_startup` (or below `app.manage`) → red.
#[test]
fn setup_runs_the_pass_after_reconcile_and_before_manage() {
    let lib: String =
        include_str!("../../lib.rs").lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    let at = |needle: &str| {
        assert_eq!(lib.matches(needle).count(), 1, "lib.rs calls `{needle}` exactly once");
        lib.find(needle).unwrap_or(0)
    };
    let reconcile = at("local_backend::reconcile_on_startup(&conn);");
    let pass = at("run_times::backfill::run_times_backfill_on_startup(&conn);");
    let manage = at("app.manage(DbState(Mutex::new(conn)));");
    assert!(reconcile < pass && pass < manage, "[ctl:startup_order] reconcile ({reconcile}) < run-times pass ({pass}) < manage ({manage})");
}
