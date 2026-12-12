//! Tests for the run-time pair (ADR-024 o28): the pure core [`decide`], the one writer
//! [`record_run_times_conn`] through the three terminal SQL writers, `run_s`, and the two source scans
//! (every SQL statement that sets `completed_at` is followed by the call; the writer is the only SQL
//! that writes the three columns).
//!
//! Each negative control is named `ctl:<name>` in an assertion message, so a red run shows which one
//! bit.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use super::*;
use crate::commands::jobs::{finalize_job_conn, set_job_results_conn, update_job_status_conn};
use crate::mcp::test_db::TestDb;
use crate::ssh_backend::{mark_cancelled_conn, RemoteCoordinates};

// ----- fixtures -----

/// `.started` as the wrapper writes it, with `started_at = epoch`.
fn started_bytes(epoch: i64) -> Vec<u8> {
    format!("pid=376681\npgid=376681\nsid=376681\nboot_id=0f6e3c1a-5b7d-4c2e-9a8b-1d2e3f4a5b6c\nstarttime=319395485\nstarted_at={epoch}\n")
        .into_bytes()
}

/// An epoch in seconds plus `millis`, as a `SystemTime`.
fn at(epoch: i64, millis: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(epoch as u64) + Duration::from_millis(millis)
}

/// 2026-12-11 08:00:00 UTC.
const T0: i64 = 1_796_976_000;

fn local(started_at: Option<i64>, completed_at: Option<i64>, exit: Option<SystemTime>, total: Option<f64>) -> Decision {
    decide(&RunEvidence { side: RunSide::Local { started_at, completed_at }, exit_mtime: exit, total_s: total })
}

fn remote(started: Option<&[u8]>, exit: Option<SystemTime>, total: Option<f64>) -> Decision {
    decide(&RunEvidence { side: RunSide::Remote { started }, exit_mtime: exit, total_s: total })
}

fn pair(start: i64, end: Option<i64>, clock: RunClock) -> Decision {
    Decision::Pair { start, end, clock, withheld: None }
}

fn withheld(start: i64, clock: RunClock, why: Withheld) -> Decision {
    Decision::Pair { start, end: None, clock, withheld: Some(why) }
}

// ----- the pure core -----

/// Both ends, floored to whole seconds: a local end from `.exit_code`'s mtime (on the laptop's clock,
/// against the row's `started_at`), a remote one against `.started`'s `started_at` (the server's).
#[test]
fn both_ends_are_floored_whole_seconds_on_one_clock() {
    assert_eq!(local(Some(T0), Some(T0 + 600), Some(at(T0 + 599, 999)), Some(599.4)), pair(T0, Some(T0 + 599), RunClock::Laptop));
    let marker = started_bytes(T0);
    assert_eq!(remote(Some(&marker), Some(at(T0 + 3_600, 870)), Some(3_600.123)), pair(T0, Some(T0 + 3_600), RunClock::Server));
    assert_eq!(floor_epoch(at(T0, 999)), Ok(T0), "floored, never rounded");
    assert!(floor_epoch(UNIX_EPOCH - Duration::from_secs(1)).is_err(), "before 1970 is not a time");
}

/// The start alone, silently: no `.exit_code` (a remote job cancelled while ORCA ran, a `lost` one, a
/// local job reconciled with no marker).
#[test]
fn no_exit_code_keeps_the_start_alone() {
    let marker = started_bytes(T0);
    assert_eq!(remote(Some(&marker), None, Some(12.0)), pair(T0, None, RunClock::Server));
    assert_eq!(local(Some(T0), Some(T0 + 9), None, None), pair(T0, None, RunClock::Laptop));
}

/// No pair: a local job that never started, a remote job with no `.started`, a `.started` that does
/// not parse (never a guess), a start no formatter renders.
#[test]
fn no_start_is_no_pair() {
    assert_eq!(local(None, Some(T0), Some(at(T0, 0)), None), Decision::NoPair(NoPair::NeverStarted));
    assert_eq!(remote(None, Some(at(T0, 0)), None), Decision::NoPair(NoPair::NoStartedMarker));
    let corrupt = b"pid=1\nstarted_at=1796976000\n";
    assert!(matches!(remote(Some(corrupt), Some(at(T0, 0)), None), Decision::NoPair(NoPair::StartedUnreadable(_))));
    assert!(matches!(remote(Some(b""), None, None), Decision::NoPair(NoPair::StartedUnreadable(_))));
    let far = started_bytes(LAST_EPOCH + 1);
    assert!(matches!(remote(Some(&far), None, None), Decision::NoPair(NoPair::StartOutOfRange(_))));
    let huge = format!("pid=1\npgid=1\nsid=1\nboot_id=0f6e3c1a-5b7d-4c2e-9a8b-1d2e3f4a5b6c\nstarttime=1\nstarted_at={}\n", u64::MAX);
    assert!(matches!(remote(Some(huge.as_bytes()), None, None), Decision::NoPair(NoPair::StartOutOfRange(_))));
}

/// `end ≥ start` (o28 item 3). NEGATIVE CONTROL (`ctl:run_swapped`): drop the `end < start` check → a
/// pair whose end lies before its start is returned (and only the v28 CHECK would stop the write) → red.
#[test]
fn an_end_before_the_start_is_withheld_and_the_start_kept() {
    let marker = started_bytes(T0);
    assert_eq!(
        remote(Some(&marker), Some(at(T0 - 30, 0)), None),
        withheld(T0, RunClock::Server, Withheld::EndBeforeStart { start: T0, end: T0 - 30 }),
        "[ctl:run_swapped]"
    );
    assert_eq!(remote(Some(&marker), Some(at(T0, 400)), None), pair(T0, Some(T0), RunClock::Server), "end = start is a 0 s run");
}

/// `|(end − start) − total| ≤ 3 s` when ORCA's `TOTAL RUN TIME` is known. NEGATIVE CONTROL
/// (`ctl:run_total`): drop the cross-check → the 10 s mismatch keeps its end → red.
#[test]
fn a_run_time_off_by_more_than_3_s_withholds_the_end() {
    let marker = started_bytes(T0);
    assert_eq!(
        remote(Some(&marker), Some(at(T0 + 110, 0)), Some(100.0)),
        withheld(T0, RunClock::Server, Withheld::TotalMismatch { run_s: 110, total_s: 100.0 }),
        "[ctl:run_total] a 10 s mismatch"
    );
    assert_eq!(remote(Some(&marker), Some(at(T0 + 103, 0)), Some(100.0)), pair(T0, Some(T0 + 103), RunClock::Server), "3 s is within");
    assert!(matches!(remote(Some(&marker), Some(at(T0 + 104, 0)), Some(100.0)), Decision::Pair { end: None, .. }), "4 s is not");
    assert!(matches!(remote(Some(&marker), Some(at(T0 + 100, 0)), Some(f64::NAN)), Decision::Pair { end: None, .. }), "a NaN total verifies nothing");
    assert_eq!(remote(Some(&marker), Some(at(T0 + 110, 0)), None), pair(T0, Some(T0 + 110), RunClock::Server), "no TOTAL RUN TIME: no cross-check");
    // Local, the same rule.
    assert!(matches!(local(Some(T0), Some(T0 + 200), Some(at(T0 + 110, 0)), Some(100.0)), Decision::Pair { end: None, .. }));
}

/// Local only, same clock: `end ≤ completed_at + 1 s`. NEGATIVE CONTROL (`ctl:run_local_bound`): drop
/// the bound → an end 2 s past `completed_at` is kept → red.
#[test]
fn a_local_end_past_completed_at_is_withheld() {
    assert_eq!(
        local(Some(T0), Some(T0 + 60), Some(at(T0 + 62, 0)), None),
        withheld(T0, RunClock::Laptop, Withheld::AfterCompleted { end: T0 + 62, completed_at: T0 + 60 }),
        "[ctl:run_local_bound]"
    );
    assert_eq!(local(Some(T0), Some(T0 + 60), Some(at(T0 + 61, 999)), None), pair(T0, Some(T0 + 61), RunClock::Laptop), "+1 s is within");
    assert_eq!(local(Some(T0), None, Some(at(T0 + 5, 0)), None), withheld(T0, RunClock::Laptop, Withheld::CompletedUnknown));
    // A remote end is never bounded by a laptop time.
    let marker = started_bytes(T0);
    assert_eq!(remote(Some(&marker), Some(at(T0 + 86_400, 0)), None), pair(T0, Some(T0 + 86_400), RunClock::Server));
}

// ----- the writer, through the terminal SQL writers -----

/// A job row: `remote` gives it the three coordinates (the v20 CHECK) and `remote_host = 'uni'`.
fn insert_job(conn: &Connection, id: &str, status: &str, remote: bool, job_dir: &Path, started_at: Option<&str>) {
    let host = remote.then_some("uni");
    let rdir = remote.then(|| format!("/r/jobs/{id}"));
    let sock = remote.then_some("/r/tsp/slot0.sock");
    conn.execute(
        "INSERT INTO jobs (id, title, input_content, status, job_dir, started_at, remote_host, remote_job_dir, remote_socket) \
         VALUES (?1, 't', '! SP', ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![id, status, job_dir.to_str().unwrap(), started_at, host, rdir, sock],
    )
    .unwrap();
}

fn job_dir(db: &TestDb, id: &str) -> PathBuf {
    let dir = db.dir.join("jobs").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Write `.exit_code` with mtime `t`.
fn exit_code(dir: &Path, t: SystemTime) {
    let path = dir.join(".exit_code");
    std::fs::write(&path, "0\n").unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(t).unwrap();
}

fn output_with_total(dir: &Path, seconds: u64) {
    let (m, s) = (seconds / 60, seconds % 60);
    std::fs::write(
        dir.join("output.out"),
        format!("****ORCA TERMINATED NORMALLY****\nTOTAL RUN TIME: 0 days 0 hours {m} minutes {s} seconds 0 msec\n"),
    )
    .unwrap();
}

type Pair = (Option<String>, Option<String>, Option<String>);

fn stored_pair(conn: &Connection, id: &str) -> Pair {
    conn.query_row("SELECT run_started_at, run_ended_at, run_clock FROM jobs WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
}

fn sql_time(conn: &Connection, epoch: i64) -> String {
    conn.query_row("SELECT datetime(?1, 'unixepoch')", [epoch], |r| r.get(0)).unwrap()
}

fn laptop_now(conn: &Connection) -> i64 {
    conn.query_row("SELECT CAST(strftime('%s', 'now') AS INTEGER)", [], |r| r.get(0)).unwrap()
}

fn epoch_of(conn: &Connection, id: &str, column: &str) -> Option<i64> {
    conn.query_row(&format!("SELECT CAST(strftime('%s', {column}) AS INTEGER) FROM jobs WHERE id = ?1"), [id], |r| r.get(0))
        .unwrap()
}

/// Decision j on a real terminal write: a remote job whose `.started` is hours away from the laptop's
/// now, finalised by `finalize_job_conn` (the poller's `finalise`). `started_at` keeps the app's own
/// observation, `completed_at` is the laptop's now — **not** the marker's time — and the server's
/// times go only into the pair, `run_clock = 'server'`. NEGATIVE CONTROL (`ctl:clock_columns`): make
/// the writer also set `started_at` (or `completed_at`) from the marker → red.
#[test]
fn a_remote_terminal_write_keeps_the_laptop_columns_on_the_laptop_clock() {
    let db = TestDb::new("run-times-remote-clock");
    let dir = job_dir(&db, "r");
    let observed = "2026-12-11 09:00:00";
    insert_job(&db.conn, "r", "running", true, &dir, Some(observed));
    let marker_start = laptop_now(&db.conn) - 5 * 3_600 + 144; // five hours ago, on a clock 144 s ahead
    std::fs::write(dir.join(".started"), started_bytes(marker_start)).unwrap();
    exit_code(&dir, at(marker_start + 600, 300));
    output_with_total(&dir, 600);

    let before = laptop_now(&db.conn);
    finalize_job_conn(&db.conn, "r", JobStatus::Completed, None).unwrap();
    let after = laptop_now(&db.conn);

    let started: Option<String> = db.conn.query_row("SELECT started_at FROM jobs WHERE id = 'r'", [], |r| r.get(0)).unwrap();
    assert_eq!(started.as_deref(), Some(observed), "[ctl:clock_columns] started_at is the app's observation, unchanged");
    let completed = epoch_of(&db.conn, "r", "completed_at").unwrap();
    assert!((before..=after).contains(&completed), "[ctl:clock_columns] completed_at {completed} is the laptop's now ({before}..={after})");
    assert_eq!(
        stored_pair(&db.conn, "r"),
        (Some(sql_time(&db.conn, marker_start)), Some(sql_time(&db.conn, marker_start + 600)), Some("server".into()))
    );
}

/// A local job through `update_job_status_conn`: `running` writes no pair (no live write); the
/// terminal arm writes `(started_at, .exit_code's mtime, laptop)`.
#[test]
fn a_local_job_gets_its_pair_at_the_terminal_write_only() {
    let db = TestDb::new("run-times-local");
    let dir = job_dir(&db, "l");
    insert_job(&db.conn, "l", "queued", false, &dir, None);
    update_job_status_conn(&db.conn, "l", "running").unwrap();
    assert_eq!(stored_pair(&db.conn, "l"), (None, None, None), "a running job has no pair");
    let start = epoch_of(&db.conn, "l", "started_at").unwrap();
    exit_code(&dir, at(start, 500));
    update_job_status_conn(&db.conn, "l", "completed").unwrap();
    let want = sql_time(&db.conn, start);
    assert_eq!(stored_pair(&db.conn, "l"), (Some(want.clone()), Some(want), Some("laptop".into())));
}

/// `mark_cancelled_conn` handles both row-4 forms (o28 item 2): `Cancelled{started:false}` has no
/// `.started` in the laptop's dir → no pair; the evidence path's `Cancelled{started:true}`, with the
/// fetched `.started` and no `.exit_code` (cancelled while ORCA ran) → the start alone.
#[test]
fn mark_cancelled_tells_the_two_row_4_forms_apart_by_the_marker() {
    let db = TestDb::new("run-times-cancelled");
    let coords = |id: &str| RemoteCoordinates { host: "uni".into(), job_dir: format!("/r/jobs/{id}"), socket: "/r/tsp/slot0.sock".into() };
    let (queued, ran) = (job_dir(&db, "q"), job_dir(&db, "c"));
    insert_job(&db.conn, "q", "queued", true, &queued, None);
    insert_job(&db.conn, "c", "running", true, &ran, Some("2026-12-11 09:00:00"));
    std::fs::write(ran.join(".started"), started_bytes(T0)).unwrap();
    assert_eq!(mark_cancelled_conn(&db.conn, "q", &coords("q"), "Cancelled.", &[JobStatus::Queued]).unwrap(), 1);
    assert_eq!(mark_cancelled_conn(&db.conn, "c", &coords("c"), "Cancelled.", &[JobStatus::Running]).unwrap(), 1);
    assert_eq!(stored_pair(&db.conn, "q"), (None, None, None));
    assert_eq!(stored_pair(&db.conn, "c"), (Some(sql_time(&db.conn, T0)), None, Some("server".into())));
}

/// Rule #9 on the write: a seam that changes the stored start after the UPDATE (a TEMP TRIGGER) fails
/// the read-back; the pair is rolled back to its savepoint, and the caller's status write stands.
/// NEGATIVE CONTROL (`ctl:run_reread`): drop the read-back comparison in `write_pair` → the shifted
/// start is kept → red.
#[test]
fn a_pair_stored_otherwise_is_rolled_back_and_the_status_stands() {
    let db = TestDb::new("run-times-reread");
    let dir = job_dir(&db, "s");
    insert_job(&db.conn, "s", "running", true, &dir, None);
    std::fs::write(dir.join(".started"), started_bytes(T0)).unwrap();
    db.conn
        .execute_batch(
            "CREATE TEMP TRIGGER shift AFTER UPDATE OF run_started_at ON jobs WHEN NEW.run_started_at IS NOT NULL \
             BEGIN UPDATE jobs SET run_started_at = datetime(NEW.run_started_at, '-1 second') WHERE id = NEW.id; END;",
        )
        .unwrap();
    let outcome = record_run_times_checked(&db.conn, "s");
    assert_eq!(outcome, RecordOutcome::NotTerminal, "still running");
    finalize_job_conn(&db.conn, "s", JobStatus::Failed, Some("x")).unwrap();
    assert_eq!(stored_pair(&db.conn, "s"), (None, None, None), "[ctl:run_reread] the shifted pair is not kept");
    let status: String = db.conn.query_row("SELECT status FROM jobs WHERE id = 's'", [], |r| r.get(0)).unwrap();
    assert_eq!(status, "failed", "the terminal write itself is not failed");
    assert!(matches!(record_run_times_checked(&db.conn, "s"), RecordOutcome::Failed(why) if why.contains("read back")));
    assert!(db.conn.is_autocommit(), "no savepoint is left open");
}

/// The same failed read-back **inside the caller's transaction** (the poller's `finalise` and
/// `finalise_evidence` pass `&tx`), verifier MED-1: the writer rolls back **only its savepoint**, so the
/// caller's status write and its later writes stand and its `COMMIT` succeeds; the pair is unchanged.
/// NEGATIVE CONTROL (`ctl:savepoint_only`): make `undo_savepoint` a plain `ROLLBACK;` → the caller's
/// transaction is gone, its commit fails and the status is not written → red.
#[test]
fn a_failed_pair_inside_the_callers_transaction_rolls_back_only_its_savepoint() {
    let db = TestDb::new("run-times-reread-tx");
    let dir = job_dir(&db, "s");
    insert_job(&db.conn, "s", "running", true, &dir, None);
    std::fs::write(dir.join(".started"), started_bytes(T0)).unwrap();
    db.conn
        .execute_batch(
            "CREATE TEMP TRIGGER shift AFTER UPDATE OF run_started_at ON jobs WHEN NEW.run_started_at IS NOT NULL \
             BEGIN UPDATE jobs SET run_started_at = datetime(NEW.run_started_at, '-1 second') WHERE id = NEW.id; END;",
        )
        .unwrap();
    let tx = db.conn.unchecked_transaction().unwrap();
    finalize_job_conn(&tx, "s", JobStatus::Failed, Some("x")).unwrap();
    let later = set_job_results_conn(&tx, "s", None, Some(12.0));
    assert!(later.is_ok(), "[ctl:savepoint_only] the caller's next write: {later:?}");
    let commit = tx.commit();
    assert!(commit.is_ok(), "[ctl:savepoint_only] the caller's transaction commits: {commit:?}");
    let (status, wall_time): (String, Option<f64>) =
        db.conn.query_row("SELECT status, wall_time FROM jobs WHERE id = 's'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((status.as_str(), wall_time), ("failed", Some(12.0)), "[ctl:savepoint_only] the caller's writes stand");
    assert_eq!(stored_pair(&db.conn, "s"), (None, None, None), "the shifted pair is not kept");
    assert!(db.conn.is_autocommit());
}

/// A panic in the body (it parses third-party bytes under the `DbState` lock) is caught: the pair is
/// unchanged, the outcome says so, nothing unwinds into the caller, and no savepoint is left open.
/// Inside a caller's transaction too. NEGATIVE CONTROL (`ctl:run_catch_unwind`): call `record_body`
/// without `catch_unwind` → the test panics → red.
#[test]
fn a_panic_in_the_writer_is_contained() {
    let db = TestDb::new("run-times-panic");
    let dir = job_dir(&db, "p");
    insert_job(&db.conn, "p", "completed", true, &dir, None);
    std::fs::write(dir.join(".started"), started_bytes(T0)).unwrap();
    let outcome = record_with(&db.conn, "p", |_| panic!("a third-party byte"));
    assert!(matches!(&outcome, RecordOutcome::Failed(why) if why.contains("a third-party byte")), "[ctl:run_catch_unwind] {outcome:?}");
    assert_eq!(stored_pair(&db.conn, "p"), (None, None, None));
    let tx = db.conn.unchecked_transaction().unwrap();
    assert!(matches!(record_with(&tx, "p", |_| panic!("again")), RecordOutcome::Failed(_)));
    assert!(matches!(record_run_times_checked(&tx, "p"), RecordOutcome::Written { end: false, withheld: None }), "the caller's transaction is usable");
    tx.commit().unwrap();
    assert_eq!(stored_pair(&db.conn, "p"), (Some(sql_time(&db.conn, T0)), None, Some("server".into())));
}

/// An unreadable `.started` writes nothing and the caller's write stands; a directory where
/// `.exit_code` should be is a read failure (the pair unchanged), not a start-only pair.
#[test]
fn unreadable_evidence_leaves_the_pair_unchanged() {
    let db = TestDb::new("run-times-unreadable");
    let dir = job_dir(&db, "u");
    insert_job(&db.conn, "u", "running", true, &dir, None);
    std::fs::write(dir.join(".started"), b"not a marker\n").unwrap();
    finalize_job_conn(&db.conn, "u", JobStatus::Failed, None).unwrap();
    assert_eq!(stored_pair(&db.conn, "u"), (None, None, None));
    assert!(matches!(record_run_times_checked(&db.conn, "u"), RecordOutcome::NoPair(NoPair::StartedUnreadable(_))));
    let long = vec![b'x'; 10_000];
    std::fs::write(dir.join(".started"), &long).unwrap();
    assert!(matches!(record_run_times_checked(&db.conn, "u"), RecordOutcome::NoPair(NoPair::StartedUnreadable(_))), "a long file is not read whole");
}

/// The v28 CHECK refuses what the writer must never write, by a direct UPDATE: an end without a
/// start, an end before its start, a clock without a start, a start without a clock, another clock.
/// NEGATIVE CONTROLS (`ctl:v28_check_end_alone`, `ctl:v28_check_order`, `ctl:v28_check_no_clock`): drop
/// the CHECK's `run_started_at IS NOT NULL`, its `run_ended_at >= run_started_at`, or its `run_clock IS
/// NOT NULL` from the v28 arm → red.
///
/// **Measured here too:** o28 item 1's original CHECK text (corrected in the ADR), which had no
/// `run_clock IS NOT NULL`, admits a start with no clock (SQLite passes a CHECK that is NULL, and
/// `NULL IN (…)` is NULL) — the reason the clause is spelled out.
#[test]
fn the_v28_check_refuses_every_illegal_pair() {
    let db = TestDb::new("run-times-check");
    insert_job(&db.conn, "k", "completed", false, &db.dir, None);
    let set = |sql: &str| db.conn.execute(&format!("UPDATE jobs SET {sql} WHERE id = 'k'"), []);
    assert!(set("run_ended_at = '2026-12-11 10:00:00', run_clock = 'server'").is_err(), "[ctl:v28_check_end_alone] an end without a start");
    assert!(
        set("run_started_at = '2026-12-11 10:00:00', run_ended_at = '2026-12-11 09:59:59', run_clock = 'server'").is_err(),
        "[ctl:v28_check_order] an end before its start"
    );
    assert!(set("run_clock = 'laptop'").is_err(), "a clock without a start");
    assert!(set("run_started_at = '2026-12-11 10:00:00'").is_err(), "[ctl:v28_check_no_clock] a start without a clock");
    assert!(
        set("run_started_at = '2026-12-11 10:00:00', run_ended_at = '2026-12-11 10:00:01'").is_err(),
        "[ctl:v28_check_no_clock] a pair without a clock"
    );
    assert!(set("run_started_at = '2026-12-11 10:00:00', run_clock = 'uni'").is_err(), "another clock");
    set("run_started_at = '2026-12-11 10:00:00', run_clock = 'server'").expect("a start alone");
    set("run_ended_at = '2026-12-11 10:00:00'").expect("an end equal to the start");
    set("run_started_at = NULL, run_ended_at = NULL, run_clock = NULL").expect("no pair");

    // o28 item 1's original text (corrected in the ADR), on a scratch table: the clockless start passes it.
    let scratch = Connection::open_in_memory().unwrap();
    scratch
        .execute_batch(
            "CREATE TABLE t (run_started_at TEXT, run_ended_at TEXT, run_clock TEXT CHECK (\
                 (run_clock IS NULL AND run_started_at IS NULL AND run_ended_at IS NULL) \
                 OR (run_clock IN ('laptop','server') AND run_started_at IS NOT NULL \
                     AND (run_ended_at IS NULL OR run_ended_at >= run_started_at))));",
        )
        .unwrap();
    assert!(
        scratch.execute("INSERT INTO t (run_started_at) VALUES ('2026-12-11 10:00:00')", []).is_ok(),
        "o28 item 1's original text (corrected in the ADR), without `run_clock IS NOT NULL`, admits a start with no clock"
    );
}

// ----- run_s -----

/// `run_s` is `end − start` in seconds, `None` unless both ends are set, `None` above 9,999,999.
#[test]
fn run_s_is_the_difference_of_both_ends_and_bounded() {
    let conn = Connection::open_in_memory().unwrap();
    let s = |a: Option<&str>, b: Option<&str>| run_s_conn(&conn, a, b).unwrap();
    assert_eq!(s(Some("2026-12-11 08:00:00"), Some("2026-12-11 09:01:05")), Some(3_665));
    assert_eq!(s(Some("2026-12-11 08:00:00"), None), None);
    assert_eq!(s(None, None), None);
    assert_eq!(s(Some("2026-12-11 08:00:00"), Some("2027-04-06 01:46:39")), Some(9_999_999), "at the bound");
    // NEGATIVE CONTROL (`ctl:run_s_bound`, with the page test): `RUN_S_SHOWN_MAX = i64::MAX` → red.
    assert_eq!(s(Some("2026-12-11 08:00:00"), Some("2027-04-06 01:46:40")), None, "[ctl:run_s_bound] past it");
    assert_eq!(s(Some("not a time"), Some("2026-12-11 08:00:00")), None);
}

// ----- the source scans -----

/// The production sources (every `.rs` under `src/` not named `tests.rs` / `*_tests.rs`), each cut
/// before its `#[cfg(test)] mod tests`, with their paths relative to `src/`.
fn production_sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    crate::text_guard_tests::rust_sources(&root, &mut files);
    assert!(files.len() > 50, "the scan found the sources: {}", files.len());
    let mut out: Vec<(String, String)> = files
        .iter()
        .map(|f| {
            let src = std::fs::read_to_string(f).unwrap();
            let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            (rel, crate::text_guard_tests::production(&src).to_string())
        })
        .collect();
    out.sort();
    out
}

/// `word` occurs in `text` as a whole identifier.
fn has_word(text: &str, word: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.match_indices(word).any(|(at, _)| {
        let edge = |c: Option<char>| !c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        edge(lower[..at].chars().next_back()) && edge(lower[at + word.len()..].chars().next())
    })
}

fn writes(literal: &str) -> bool {
    has_word(literal, "insert") || has_word(literal, "update") || has_word(literal, "replace")
}

/// The offsets in `src` (comment lines skipped) where `completed_at` is assigned: `completed_at` then
/// optional blanks then one `=` (not `==`).
fn completed_at_assignments(src: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut offset = 0;
    for line in src.split_inclusive('\n') {
        if !line.trim_start().starts_with("//") {
            for (at, _) in line.match_indices("completed_at") {
                let before = line[..at].chars().next_back();
                let rest = line[at + "completed_at".len()..].trim_start();
                let ident = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                if !ident(before) && rest.starts_with('=') && !rest.starts_with("==") {
                    out.push(offset + at);
                }
            }
        }
        offset += line.len();
    }
    out
}

/// The function enclosing byte `at` of `src`: `(name, start of its `fn` line, end of its body)`. The
/// body ends at the first later line that is exactly the `fn` line's indentation followed by `}` — so
/// an indented method ends at its own closing brace, never at its `impl`'s (verifier LOW-1 (b)); a
/// one-line `fn … { … }` ends with its line. A nested `fn` whose body closes before `at` is skipped.
fn enclosing_fn(src: &str, at: usize) -> Option<(String, usize, usize)> {
    let mut offset = 0;
    let mut fns: Vec<(String, usize, String, bool)> = Vec::new();
    for line in src.split_inclusive('\n') {
        if offset > at {
            break;
        }
        let trimmed = line.trim_start();
        let decl = ["pub(crate) async fn ", "pub(crate) fn ", "pub(super) fn ", "pub async fn ", "pub fn ", "async fn ", "fn "]
            .iter()
            .find_map(|p| trimmed.strip_prefix(p));
        if let Some(rest) = decl {
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let indent = line[..line.len() - trimmed.len()].to_string();
            let one_line = trimmed.trim_end().ends_with('}') && trimmed.contains('{');
            fns.push((name, offset, indent, one_line));
        }
        offset += line.len();
    }
    for (name, start, indent, one_line) in fns.into_iter().rev() {
        let end = if one_line {
            start + src[start..].find('\n').map_or(src.len() - start, |i| i + 1)
        } else {
            let close = format!("\n{indent}}}");
            let mut search = start;
            loop {
                let Some(i) = src[search..].find(&close) else { break src.len() };
                let after = search + i + close.len();
                if src[after..].starts_with('\n') || after == src.len() {
                    break after;
                }
                search = after;
            }
        };
        if end > at {
            return Some((name, start, end));
        }
    }
    None
}

/// The `completed_at` assignments of `src` (as `file:line`) whose own function does not call
/// `record_run_times_conn(` after them.
fn uncovered_completed_at_writes(file: &str, src: &str) -> (Vec<String>, Vec<String>) {
    let (mut sites, mut missing) = (Vec::new(), Vec::new());
    for at in completed_at_assignments(src) {
        let line = src[..at].matches('\n').count() + 1;
        let end = enclosing_fn(src, at).map_or(src.len(), |(_, _, end)| end);
        sites.push(format!("{file}:{line}"));
        if !src[at..end].contains("record_run_times_conn(") {
            missing.push(format!("{file}:{line}"));
        }
    }
    (sites, missing)
}

/// **The terminal-writer coverage test** (o28 item 4): every production SQL statement that sets
/// `completed_at` — the terminal writes — is followed, in its own function, by
/// `record_run_times_conn(`, so a path that makes a job terminal cannot skip the pair (the backfill
/// skips rows whose `run_clock` is set, so a skipped end would be lost for good). Two scans agree: the
/// string literals that write `completed_at` (any SQL form, an INSERT included) and the source offsets
/// of `completed_at =`; each offset's function (bounded by [`enclosing_fn`]) must call the writer after
/// it. The three writers are pinned by file. NEGATIVE CONTROL (`ctl:terminal_coverage`): remove the call
/// from one writer (e.g. `mark_cancelled_conn`) → red, naming it.
#[test]
fn every_statement_that_sets_completed_at_is_followed_by_the_pair_writer() {
    let mut literals: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut sites: Vec<String> = Vec::new();
    for (file, src) in production_sources() {
        for literal in crate::text_guard_tests::string_literals(&src) {
            if has_word(&literal, "completed_at") && writes(&literal) {
                literals.push(format!("{file}: {}", literal.split_whitespace().collect::<Vec<_>>().join(" ")));
            }
        }
        let (s, m) = uncovered_completed_at_writes(&file, &src);
        sites.extend(s);
        missing.extend(m);
    }
    assert_eq!(literals.len(), 3, "the SQL that writes completed_at:\n{}", literals.join("\n"));
    assert_eq!(sites.len(), literals.len(), "every writing literal is located: {sites:?} vs\n{}", literals.join("\n"));
    let files: Vec<&str> = sites.iter().map(|s| s.split(':').next().unwrap_or("")).collect();
    assert_eq!(files, ["commands/jobs.rs", "commands/jobs.rs", "ssh_backend.rs"], "{sites:?}");
    assert_eq!(missing, Vec::<String>::new(), "[ctl:terminal_coverage] a terminal write not followed by record_run_times_conn");
}

/// The body bound of the coverage scan (verifier LOW-1 (b)): in an `impl`, a method that sets
/// `completed_at` without the call is a miss even when a **sibling** method calls the writer — the
/// body ends at the method's own closing brace, not at the `impl`'s. Also a nested `fn` before the
/// site is not taken as the enclosing one. NEGATIVE CONTROL (`ctl:fn_body_bound`): end the body at the
/// first `"\n}\n"` again (in `enclosing_fn`) → the sibling's call masks the miss → red.
#[test]
fn a_sibling_methods_call_does_not_cover_a_miss() {
    let src = "impl Poller {\n    fn finish(&self) {\n        fn helper() -> u8 { 1 }\n        let _ = helper();\n        \
               conn.execute(\"UPDATE jobs SET status = 'failed', completed_at = datetime('now') WHERE id = ?1\", [id]);\n    }\n\n    \
               fn other(&self) {\n        record_run_times_conn(conn, id);\n    }\n}\n";
    let (sites, missing) = uncovered_completed_at_writes("x.rs", src);
    assert_eq!(sites, ["x.rs:5"]);
    assert_eq!(missing, ["x.rs:5"], "[ctl:fn_body_bound] the sibling method's call must not cover the miss");
    let at = src.find("completed_at").unwrap();
    assert_eq!(enclosing_fn(src, at).map(|(name, ..)| name).as_deref(), Some("finish"));
}

/// The values a terminal write sets `status` to (`JobStatus::is_terminal`).
const TERMINAL_STATUSES: [&str; 5] = ["completed", "parsed", "failed", "cancelled", "lost"];

/// The functions that may write `status` with a terminal value or a bound parameter: the three
/// terminal SQL writers, each followed by `record_run_times_conn` (the test above).
const TERMINAL_WRITERS: [(&str, &str); 3] =
    [("commands/jobs.rs", "finalize_job_conn"), ("commands/jobs.rs", "update_job_status_conn"), ("ssh_backend.rs", "mark_cancelled_conn")];

/// The INSERTs that name `status`, each explained: the job insert writes `JobStatus::Draft` (never
/// terminal); the other three are `#[cfg(test)]` fixtures (`mcp/mod.rs`, `mcp/tools/mod.rs` gate them),
/// which seed rows as tests need them.
const STATUS_INSERTS: [(&str, &str); 4] = [
    ("commands/jobs.rs", "create_job_with_source_conn"),
    ("mcp/create_job_test_support.rs", "*"),
    ("mcp/test_db.rs", "*"),
    ("mcp/tools/test_support.rs", "*"),
];

/// What a writing SQL literal does to `jobs.status`.
#[derive(Debug, PartialEq)]
enum StatusWrite {
    None,
    /// `status = '<value>'` with a non-terminal value.
    NonTerminal,
    /// `status = '<terminal value>'`, an interpolated `status = '{…}'`, or `status = ?N`.
    TerminalOrParam,
    /// An INSERT naming `status`.
    Insert,
    /// `status` assigned something this scan does not classify (a CASE, a column).
    Unclassified(String),
}

fn status_write(literal: &str) -> StatusWrite {
    let text = literal.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = text.to_ascii_lowercase();
    if !has_word(&lower, "status") || !writes(&lower) {
        return StatusWrite::None;
    }
    if has_word(&lower, "insert") || has_word(&lower, "replace") {
        return StatusWrite::Insert;
    }
    // The SET clause of an UPDATE: from ` set ` to ` where ` (a WHERE's `status = ?3` is a filter).
    let Some(set_at) = lower.find(" set ") else { return StatusWrite::None };
    let set = &lower[set_at + 5..lower[set_at..].find(" where ").map_or(lower.len(), |w| set_at + w)];
    let mut found = StatusWrite::None;
    for (at, _) in set.match_indices("status") {
        let before = set[..at].chars().next_back();
        let after = set[at + "status".len()..].chars().next();
        let ident = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if ident(before) || ident(after) {
            continue;
        }
        let rest = set[at + "status".len()..].trim_start();
        let Some(value) = rest.strip_prefix('=').map(str::trim_start) else {
            return StatusWrite::Unclassified(text.clone());
        };
        let quoted = value.strip_prefix('\'').and_then(|v| v.split('\'').next());
        found = match quoted {
            Some(v) if TERMINAL_STATUSES.contains(&v) => StatusWrite::TerminalOrParam,
            // A `format!`-interpolated value (`'{}'`, `'{status}'`) may be terminal (verifier LOW-A).
            Some(v) if v.contains('{') => StatusWrite::TerminalOrParam,
            Some(_) => StatusWrite::NonTerminal,
            None if value.starts_with('?') => StatusWrite::TerminalOrParam,
            None => return StatusWrite::Unclassified(text.clone()),
        };
        if found == StatusWrite::TerminalOrParam {
            return found;
        }
    }
    found
}

/// The functions of `src` holding `literal`: located by the longest prefix of the literal that occurs
/// in the source right after a `"` (a `\`-continued literal matches up to its first line break).
fn functions_holding(src: &str, literal: &str) -> Vec<String> {
    let chars: Vec<char> = literal.chars().collect();
    for n in (8..=chars.len().min(80)).rev() {
        let needle: String = std::iter::once('"').chain(chars[..n].iter().copied()).collect();
        let hits: Vec<String> =
            src.match_indices(&needle).map(|(at, _)| enclosing_fn(src, at).map_or_else(|| "<none>".to_string(), |(name, ..)| name)).collect();
        if !hits.is_empty() {
            return hits;
        }
    }
    vec!["<not located>".to_string()]
}

/// **Every terminal status write is one of the three writers** (verifier LOW-1 (a)): the
/// `completed_at` scan above sees only writes that stamp `completed_at`; a terminal write that skipped
/// it (`UPDATE jobs SET status = 'lost', error_message = 'gone' WHERE id = ?1`) would make a job
/// terminal with no pair and no end. So every production SQL literal whose SET clause gives `status` a
/// terminal value or a bound parameter (`?N`, which may be terminal) must sit in one of
/// [`TERMINAL_WRITERS`]; an INSERT naming `status` must be one of [`STATUS_INSERTS`]; a `status`
/// assignment the scan cannot classify fails. A non-terminal literal (`'queued'`, `'running'`,
/// `'cancelling'`) is fine. NEGATIVE CONTROL (`ctl:stray_terminal_status`): add
/// `conn.execute("UPDATE jobs SET status = 'lost', error_message = 'gone' WHERE id = ?1", …)` to any
/// production function → red.
#[test]
fn every_terminal_status_write_is_one_of_the_three_writers() {
    let mut stray: Vec<String> = Vec::new();
    let mut seen_terminal = 0;
    for (file, src) in production_sources() {
        for literal in crate::text_guard_tests::string_literals(&src) {
            let short = literal.split_whitespace().collect::<Vec<_>>().join(" ");
            match status_write(&literal) {
                StatusWrite::None | StatusWrite::NonTerminal => {}
                StatusWrite::Unclassified(text) => stray.push(format!("{file}: unclassified status write: {text}")),
                StatusWrite::TerminalOrParam => {
                    for f in functions_holding(&src, &literal) {
                        seen_terminal += 1;
                        if !TERMINAL_WRITERS.contains(&(file.as_str(), f.as_str())) {
                            stray.push(format!("{file} in {f}: {short}"));
                        }
                    }
                }
                StatusWrite::Insert => {
                    for f in functions_holding(&src, &literal) {
                        let allowed = STATUS_INSERTS.iter().any(|(af, an)| *af == file && (*an == "*" || *an == f));
                        if !allowed {
                            stray.push(format!("{file} in {f}: an INSERT naming status: {short}"));
                        }
                    }
                }
            }
        }
    }
    assert!(seen_terminal >= 6, "the scan sees the three writers' terminal and `?N` writes: {seen_terminal}");
    assert_eq!(stray, Vec::<String>::new(), "[ctl:stray_terminal_status] a status write outside the three terminal writers");
}

/// The classifier of the scan above, on the shapes it meets.
#[test]
fn status_writes_are_classified() {
    assert_eq!(status_write("UPDATE jobs SET status = 'lost', error_message = 'gone' WHERE id = ?1"), StatusWrite::TerminalOrParam);
    assert_eq!(status_write("UPDATE jobs SET status = ?1 WHERE id = ?2"), StatusWrite::TerminalOrParam);
    // Verifier LOW-A. NEGATIVE CONTROL (`ctl:interpolated_status`): drop the `contains('{')` arm → red.
    assert_eq!(
        status_write("UPDATE jobs SET status = '{}' WHERE id = ?1"),
        StatusWrite::TerminalOrParam,
        "[ctl:interpolated_status] an interpolated value may be terminal"
    );
    assert_eq!(status_write("UPDATE jobs SET status = 'running', started_at = datetime('now') WHERE id = ?1 AND status = 'queued'"), StatusWrite::NonTerminal);
    assert_eq!(status_write("UPDATE jobs SET error_message = ?1 WHERE id = ?2 AND status = ?3"), StatusWrite::None, "a WHERE filter is not a write");
    assert_eq!(status_write("UPDATE jobs SET cancel_sent_at = NULL WHERE status IN ('queued')"), StatusWrite::None);
    assert!(matches!(status_write("UPDATE jobs SET status = CASE WHEN x THEN 'failed' END"), StatusWrite::Unclassified(_)));
    assert_eq!(status_write("INSERT INTO jobs (id, status) VALUES (?1, ?2)"), StatusWrite::Insert);
}

/// The writer is the only SQL that writes `run_started_at` / `run_ended_at` / `run_clock` (o28 item 4),
/// and the backfill reaches them only through it. NEGATIVE CONTROL (`ctl:run_stray_write`): add
/// `conn.execute("UPDATE jobs SET run_clock = NULL WHERE id = ?1", …)` to any production file → a
/// second hit → red.
#[test]
fn the_pair_writer_is_the_only_sql_that_writes_the_three_columns() {
    let mut hits = Vec::new();
    for (file, src) in production_sources() {
        for literal in crate::text_guard_tests::string_literals(&src) {
            let names = ["run_started_at", "run_ended_at", "run_clock"].iter().any(|c| has_word(&literal, c));
            if names && writes(&literal) {
                hits.push(format!("{file}: {}", literal.split_whitespace().collect::<Vec<_>>().join(" ")));
            }
        }
    }
    assert_eq!(hits.len(), 1, "[ctl:run_stray_write] the writes of the run-time columns:\n{}", hits.join("\n"));
    assert!(hits[0].starts_with("run_times.rs: UPDATE jobs SET run_started_at = datetime(?2, 'unixepoch')"), "{hits:?}");
}
