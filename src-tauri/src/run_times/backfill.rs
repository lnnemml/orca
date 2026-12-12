//! The one-shot backfill of run times (ADR-024 o28 item 5), built like ADR-031 L3's
//! (`lineage/backfill.rs`): one pass, [`backfill_run_times_conn`], over the terminal jobs that ended
//! before the pair writer existed, behind the `run_times_backfill` settings key
//! ([`run_times_backfill_on_startup`]). `lib.rs` setup calls it **after `reconcile_on_startup`** (and
//! after the lineage pass) and before `app.manage`, on the setup connection, so no poller runs at the
//! same time (`tests::setup_runs_the_pass_after_reconcile_and_before_manage` pins the order).
//!
//! - It selects jobs in `completed`, `parsed`, `failed`, `cancelled`, `lost` whose `run_clock` is NULL
//!   and writes each through [`record_run_times_checked`] — the same reads, post-conditions and write
//!   as a terminal write, so the stored `wall_time` is the cross-check (no `output.out` is read for a
//!   row that has one). Only the laptop's own copies are read; no ssh.
//! - **It never fails.** A row with no pair, an end withheld, or a failure (a read, a write, a
//!   post-condition, a panic contained by the row's `catch_unwind`) is counted and left as it was; the
//!   pass goes on. `completed` is false only when the listing failed or the pass's transaction could
//!   not commit.
//! - The pass runs in one transaction (one commit for hundreds of rows at startup); each row writes
//!   under its own savepoint.

use rusqlite::Connection;

use super::{record_run_times_checked, RecordOutcome};
use crate::commands::settings::set_setting_conn;

/// The settings key that marks the pass done. Set only after a run whose report says `completed`
/// (also when no row needed a write); any value means done.
pub(crate) const RUN_TIMES_BACKFILL_KEY: &str = "run_times_backfill";

/// The value [`run_times_backfill_on_startup`] writes under [`RUN_TIMES_BACKFILL_KEY`].
const MARKER_DONE: &str = "completed";

/// The pass's counts, one per listed row (`listed` = the sum of the rest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunTimesBackfillReport {
    /// The listing succeeded and the transaction committed.
    pub completed: bool,
    pub listed: usize,
    /// A start and an end written.
    pub both: usize,
    /// A start written with no end: there was no `.exit_code`.
    pub start_only: usize,
    /// A start written, an existing end withheld by a post-condition (logged).
    pub end_withheld: usize,
    /// No pair (never started, no `.started`, or an unreadable start): nothing written.
    pub no_pair: usize,
    /// A read, the write, its post-condition, or a panic: nothing written (logged).
    pub failed: usize,
}

/// The pass behind its marker, as `lib.rs` calls it on the setup connection:
/// - the marker is set → nothing runs, `None`;
/// - otherwise [`backfill_run_times_conn`] runs once and its report is returned; the marker is set
///   only when the report says `completed`, so a run that could not list its rows runs again at the
///   next start (the pass is idempotent: it lists only rows with no pair).
///
/// **It never fails and never blocks startup.** A marker that cannot be read is logged and the pass
/// runs anyway; one that cannot be written is logged and the pass runs again next time. **A panic is
/// contained** (the L3 precedent): the whole pass runs under `catch_unwind`; a panic ends it, is
/// logged, leaves the marker unset and returns `None`, and the pass's open transaction is rolled back,
/// so `app.manage` gets a usable connection.
pub(crate) fn run_times_backfill_on_startup(conn: &Connection) -> Option<RunTimesBackfillReport> {
    run_times_backfill_on_startup_with(conn, backfill_run_times_conn)
}

/// [`run_times_backfill_on_startup`] with the pass injected — the seam the whole-pass panic test uses.
fn run_times_backfill_on_startup_with(
    conn: &Connection,
    pass: impl FnOnce(&Connection) -> RunTimesBackfillReport,
) -> Option<RunTimesBackfillReport> {
    let marked = conn.query_row("SELECT 1 FROM settings WHERE key = ?1", [RUN_TIMES_BACKFILL_KEY], |_| Ok(()));
    match marked {
        Ok(()) => return None,
        Err(rusqlite::Error::QueryReturnedNoRows) => {}
        Err(e) => eprintln!("run times backfill: the `{RUN_TIMES_BACKFILL_KEY}` marker could not be read ({e}); running the pass"),
    }
    let report = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pass(conn))) {
        Ok(report) => report,
        Err(payload) => {
            let what = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a non-text panic".to_string());
            eprintln!("run times backfill: the pass panicked ({what}); the `{RUN_TIMES_BACKFILL_KEY}` marker is not set, startup goes on");
            if !conn.is_autocommit() {
                if let Err(e) = conn.execute_batch("ROLLBACK") {
                    eprintln!("run times backfill: the open transaction could not be rolled back: {e}");
                }
            }
            return None;
        }
    };
    if report.completed {
        if let Err(e) = set_setting_conn(conn, RUN_TIMES_BACKFILL_KEY, MARKER_DONE) {
            eprintln!("run times backfill: the `{RUN_TIMES_BACKFILL_KEY}` marker could not be set ({e}); the pass runs again at the next start");
        }
    } else {
        eprintln!("run times backfill: the run did not complete; the `{RUN_TIMES_BACKFILL_KEY}` marker is not set, so it runs again at the next start");
    }
    Some(report)
}

/// The one pass. Never fails; prints one stderr line with the counts.
pub fn backfill_run_times_conn(conn: &Connection) -> RunTimesBackfillReport {
    backfill_with(conn, record_run_times_checked)
}

/// [`backfill_run_times_conn`] with the per-row writer injected — the seam the row-panic test uses.
fn backfill_with(conn: &Connection, record: impl Fn(&Connection, &str) -> RecordOutcome) -> RunTimesBackfillReport {
    let mut report = RunTimesBackfillReport::default();
    let ids = match list_rows(conn) {
        Ok(ids) => ids,
        Err(e) => {
            eprintln!("run times backfill: the jobs could not be listed: {e}");
            return report;
        }
    };
    // One transaction for the pass; dropping it unfinished (an early return, or the unwinding of a
    // panic) rolls it back.
    let tx = match conn.unchecked_transaction() {
        Ok(tx) => tx,
        Err(e) => {
            eprintln!("run times backfill: the transaction could not begin: {e}");
            return report;
        }
    };
    for id in &ids {
        report.listed += 1;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(&tx, id)))
            .unwrap_or_else(|_| RecordOutcome::Failed("the row's write panicked".into()));
        if let Some(warning) = outcome.warning() {
            eprintln!("run times backfill: job {id}: {warning}");
        }
        match outcome {
            RecordOutcome::Written { end: true, .. } => report.both += 1,
            RecordOutcome::Written { end: false, withheld: None } => report.start_only += 1,
            RecordOutcome::Written { end: false, withheld: Some(_) } => report.end_withheld += 1,
            RecordOutcome::NoPair(_) => report.no_pair += 1,
            // Listed as terminal with no pair, then not terminal: it changed under the pass. Counted
            // as a failure (nothing written).
            RecordOutcome::NotTerminal | RecordOutcome::Failed(_) => report.failed += 1,
        }
    }
    match tx.commit() {
        Ok(()) => report.completed = true,
        Err(e) => eprintln!("run times backfill: the pass could not commit: {e}"),
    }
    let r = report;
    eprintln!(
        "run times backfill: completed={}; listed={} both={} start_only={} end_withheld={} no_pair={} failed={}",
        r.completed, r.listed, r.both, r.start_only, r.end_withheld, r.no_pair, r.failed
    );
    report
}

/// The terminal jobs with no pair, in rowid order.
fn list_rows(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM jobs WHERE status IN ('completed', 'parsed', 'failed', 'cancelled', 'lost') \
           AND run_clock IS NULL ORDER BY rowid",
    )?;
    let ids = stmt.query_map([], |r| r.get(0))?.collect();
    ids
}

#[cfg(test)]
mod tests;
