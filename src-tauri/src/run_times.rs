//! A job's real run times (ADR-024 o28, unit A10): `jobs.run_started_at`, `jobs.run_ended_at` and
//! `jobs.run_clock` (schema v28).
//!
//! **One clock per pair (Decision j).** Both ends of a pair are taken on the host `run_clock` names,
//! so their difference is a real duration; neither is ever compared with `created_at`, `started_at`
//! or `completed_at`, which stay the app's own events on the laptop's clock. No skew is ever
//! subtracted (uni's drifts: `wiki/architecture/job-timestamps.md`).
//!
//! **Sources** (o28 item 2), all read from the **laptop's** job dir, never over ssh:
//!
//! | job | start | end | clock |
//! |---|---|---|---|
//! | local | the row's `started_at` (written at spawn) | `.exit_code`'s mtime (laptop-written) | `laptop` |
//! | remote | `.started`'s `started_at` ([`parse_started`]) | `.exit_code`'s mtime in the laptop copy (the server's, kept by `rsync -a`) | `server` |
//!
//! **Post-conditions** (o28 item 3, rule #9), in [`decide`]: both ends are floored to whole seconds;
//! an end is kept only if `end ≥ start`; when ORCA's `TOTAL RUN TIME` is known, only if
//! `|(end − start) − total| ≤ 3 s`; for a local job only if `end ≤ completed_at + 1 s`. A rejected end
//! is withheld (NULL), the start is kept, and a warning names the job. A `.started` that does not parse
//! gives no pair — never a guess.
//!
//! **One writer.** [`record_run_times_conn`] is the only SQL that writes the three columns. It is
//! called from inside the three terminal SQL writers (`commands::jobs::finalize_job_conn`, the terminal
//! arm of `update_job_status_conn`, `ssh_backend::mark_cancelled_conn`) and by the backfill
//! ([`backfill`]); a test scans the production sources for both facts. It never fails its caller and
//! never takes `DbState`'s lock: the caller passes its transaction or its locked connection.
//!
//! **Warnings** are `eprintln!` lines prefixed `run times:` (the crate has no logging facade; the ADR's
//! `warn!` is this).

use std::cell::Cell;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::AppError;
use crate::local_backend::{read_tail, RESULT_TAIL_BYTES};
use crate::models::job::JobStatus;
use crate::remote::markers::parse_started;
use crate::result_extraction::extract_wall_time;

// The one-shot startup pass over old jobs (o28 item 5), run by `lib.rs` setup after
// `reconcile_on_startup` and before `app.manage`.
pub(crate) mod backfill;

/// The tolerance of the `TOTAL RUN TIME` cross-check, seconds (o28 item 3; measured envelope ±2.12 s
/// remote after flooring, ±0.95 s local).
pub(crate) const TOTAL_TOLERANCE_S: f64 = 3.0;

/// How far a local end may lie past `completed_at`, seconds (o28 item 3; measured equal on 95/95).
pub(crate) const LOCAL_COMPLETED_SLACK_S: i64 = 1;

/// The largest `run_s` the MCP tools serve (o28 item 6): above it the value is `null`, so a bogus epoch
/// on a job with no `TOTAL RUN TIME` cross-check cannot push a page over its cap (7 digits).
pub(crate) const RUN_S_SHOWN_MAX: i64 = 9_999_999;

/// The latest epoch the one formatter renders: `datetime(253402300799, 'unixepoch')` is
/// `9999-12-31 23:59:59`; past it SQLite returns NULL. An epoch outside `0..=LAST_EPOCH` is not a time.
const LAST_EPOCH: i64 = 253_402_300_799;

/// `.started` is six short lines (`remote/markers.rs`); anything longer is not one and is not read
/// further.
const STARTED_MAX_BYTES: u64 = 4096;

/// The savepoint [`record_run_times_conn`] writes under (so a failed post-condition, or a panic, leaves
/// the pair as it was, inside or outside the caller's transaction).
const SAVEPOINT: &str = "record_run_times";

/// The host whose clock both ends of a pair were read on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunClock {
    Laptop,
    Server,
}

impl RunClock {
    /// The stored value (the v28 CHECK admits exactly these).
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            RunClock::Laptop => "laptop",
            RunClock::Server => "server",
        }
    }
}

/// Where a job's start comes from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RunSide<'a> {
    /// A local job: its stored `started_at` and `completed_at` as epoch seconds (SQLite's
    /// `strftime('%s', …)`); `None` = NULL or not a time.
    Local { started_at: Option<i64>, completed_at: Option<i64> },
    /// A remote job: the bytes of the laptop copy's `.started`; `None` = no such file.
    Remote { started: Option<&'a [u8]> },
}

/// Everything [`decide`] reads, already gathered from the row and the laptop's job dir.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RunEvidence<'a> {
    pub side: RunSide<'a>,
    /// `.exit_code`'s mtime in the laptop's job dir; `None` = no `.exit_code`.
    pub exit_mtime: Option<SystemTime>,
    /// ORCA's `TOTAL RUN TIME` in seconds, when known: the stored `wall_time`, else the bounded tail of
    /// `output.out`. `None` (a failed or cancelled ORCA) = no cross-check.
    pub total_s: Option<f64>,
}

/// Why a job gets no pair.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NoPair {
    /// A local job with no `started_at`: it never started (a spawn failure, cancelled while queued).
    NeverStarted,
    /// A remote job with no `.started` in the laptop's copy (cancelled while queued, nothing fetched).
    NoStartedMarker,
    /// `.started` is there and does not parse (never a guess).
    StartedUnreadable(String),
    /// The start is not a time the formatter renders.
    StartOutOfRange(String),
}

impl NoPair {
    /// The ordinary cases are silent; an unreadable or impossible start is a warning.
    fn warning(&self) -> Option<String> {
        match self {
            NoPair::NeverStarted | NoPair::NoStartedMarker => None,
            NoPair::StartedUnreadable(why) => Some(format!("`.started` does not parse ({why}); no run times")),
            NoPair::StartOutOfRange(what) => Some(format!("the start {what} is not a time; no run times")),
        }
    }
}

/// Why an end that exists was withheld (the start is kept).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Withheld {
    /// `.exit_code`'s mtime is not a time (before 1970, or past year 9999).
    EndUnreadable(String),
    /// The end lies before the start.
    EndBeforeStart { start: i64, end: i64 },
    /// `end − start` differs from ORCA's `TOTAL RUN TIME` by more than [`TOTAL_TOLERANCE_S`].
    TotalMismatch { run_s: i64, total_s: f64 },
    /// A local end past `completed_at + 1 s` (same clock).
    AfterCompleted { end: i64, completed_at: i64 },
    /// A local job whose `completed_at` is not a time: the bound cannot be checked.
    CompletedUnknown,
}

impl Withheld {
    fn describe(&self) -> String {
        match self {
            Withheld::EndUnreadable(why) => format!("the end is not a time ({why})"),
            Withheld::EndBeforeStart { start, end } => format!("the end {end} lies before the start {start}"),
            Withheld::TotalMismatch { run_s, total_s } => {
                format!("end − start = {run_s} s differs from TOTAL RUN TIME {total_s:.3} s by more than {TOTAL_TOLERANCE_S} s")
            }
            Withheld::AfterCompleted { end, completed_at } => {
                format!("the local end {end} lies more than {LOCAL_COMPLETED_SLACK_S} s past completed_at {completed_at}")
            }
            Withheld::CompletedUnknown => "the local job's completed_at is not a time; the end bound cannot be checked".into(),
        }
    }
}

/// What [`decide`] makes of the evidence.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Decision {
    NoPair(NoPair),
    /// Epoch seconds on `clock`; `end` is `None` when there is no `.exit_code` or it was `withheld`.
    Pair { start: i64, end: Option<i64>, clock: RunClock, withheld: Option<Withheld> },
}

/// A time as whole epoch seconds, floored (o28 item 3). Before 1970 is not a time here.
pub(crate) fn floor_epoch(t: SystemTime) -> Result<i64, String> {
    let since = t.duration_since(UNIX_EPOCH).map_err(|e| format!("before 1970 by {:?}", e.duration()))?;
    i64::try_from(since.as_secs()).map_err(|_| format!("{} s is past any time", since.as_secs()))
}

/// Within what the formatter renders.
fn renderable(epoch: i64) -> bool {
    (0..=LAST_EPOCH).contains(&epoch)
}

/// **The pure core** (o28 items 2–3): the pair the evidence supports, or why there is none.
pub(crate) fn decide(evidence: &RunEvidence) -> Decision {
    let (start, clock, completed_at) = match &evidence.side {
        RunSide::Local { started_at: None, .. } => return Decision::NoPair(NoPair::NeverStarted),
        RunSide::Local { started_at: Some(start), completed_at } => (*start, RunClock::Laptop, Some(*completed_at)),
        RunSide::Remote { started: None } => return Decision::NoPair(NoPair::NoStartedMarker),
        RunSide::Remote { started: Some(raw) } => match parse_started(raw) {
            Err(e) => return Decision::NoPair(NoPair::StartedUnreadable(e.to_string())),
            Ok(marker) => match i64::try_from(marker.started_at) {
                Ok(start) => (start, RunClock::Server, None),
                Err(_) => return Decision::NoPair(NoPair::StartOutOfRange(format!("started_at={}", marker.started_at))),
            },
        },
    };
    if !renderable(start) {
        return Decision::NoPair(NoPair::StartOutOfRange(start.to_string()));
    }
    let start_only = |withheld: Option<Withheld>| Decision::Pair { start, end: None, clock, withheld };

    let Some(mtime) = evidence.exit_mtime else { return start_only(None) };
    let end = match floor_epoch(mtime) {
        Ok(end) if renderable(end) => end,
        Ok(end) => return start_only(Some(Withheld::EndUnreadable(format!("{end} s")))),
        Err(why) => return start_only(Some(Withheld::EndUnreadable(why))),
    };
    if end < start {
        return start_only(Some(Withheld::EndBeforeStart { start, end }));
    }
    let run_s = end - start;
    if let Some(total_s) = evidence.total_s {
        // A NaN total fails the comparison too: an unverifiable end is withheld, not trusted.
        let within = (run_s as f64 - total_s).abs() <= TOTAL_TOLERANCE_S;
        if !within {
            return start_only(Some(Withheld::TotalMismatch { run_s, total_s }));
        }
    }
    if let Some(completed_at) = completed_at {
        match completed_at {
            None => return start_only(Some(Withheld::CompletedUnknown)),
            Some(completed_at) if end > completed_at.saturating_add(LOCAL_COMPLETED_SLACK_S) => {
                return start_only(Some(Withheld::AfterCompleted { end, completed_at }));
            }
            Some(_) => {}
        }
    }
    Decision::Pair { start, end: Some(end), clock, withheld: None }
}

/// What one [`record_run_times_conn`] call did.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RecordOutcome {
    /// The row is not terminal (or does not exist): nothing read, nothing written. A running job has
    /// no pair (o28 item 4: no live write).
    NotTerminal,
    /// No pair: nothing written (the columns stay as they were).
    NoPair(NoPair),
    /// The pair was written and verified; `end` says whether it has an end, `withheld` why not when
    /// an `.exit_code` existed.
    Written { end: bool, withheld: Option<Withheld> },
    /// A read, the write or its post-condition failed, or a panic was caught: the pair is unchanged.
    Failed(String),
}

impl RecordOutcome {
    /// The line a caller logs, if any.
    pub(crate) fn warning(&self) -> Option<String> {
        match self {
            RecordOutcome::NotTerminal | RecordOutcome::Written { withheld: None, .. } => None,
            RecordOutcome::NoPair(why) => why.warning(),
            RecordOutcome::Written { withheld: Some(w), .. } => Some(format!("end withheld, start kept: {}", w.describe())),
            RecordOutcome::Failed(why) => Some(format!("pair unchanged: {why}")),
        }
    }
}

/// **The only writer of the run-time pair** (o28 item 4). Reads job `job_id`'s row and its laptop job
/// dir, applies [`decide`], and writes `(start, end, clock)` — only for a terminal row. It never fails
/// the caller: any failure (a read, the write, the post-condition, a panic) leaves the pair as it was
/// and logs a warning naming the job. Panic-free by construction (no `unwrap`, no indexing; every parse
/// returns a `Result`) and the body also runs under `catch_unwind`, because it parses third-party bytes
/// while the caller holds `DbState`'s lock. It never takes that lock itself.
pub(crate) fn record_run_times_conn(conn: &Connection, job_id: &str) {
    if let Some(warning) = record_run_times_checked(conn, job_id).warning() {
        eprintln!("run times: job {job_id}: {warning}");
    }
}

/// [`record_run_times_conn`] returning what it did (the backfill counts it). Never panics.
pub(crate) fn record_run_times_checked(conn: &Connection, job_id: &str) -> RecordOutcome {
    record_with(conn, job_id, decide)
}

/// [`record_run_times_checked`] with the decision injected — the seam the panic-containment test uses.
fn record_with(conn: &Connection, job_id: &str, decide: impl Fn(&RunEvidence) -> Decision) -> RecordOutcome {
    let savepoint_open = Cell::new(false);
    let body = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record_body(conn, job_id, &decide, &savepoint_open)));
    match body {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(e)) => RecordOutcome::Failed(e.to_string()),
        Err(payload) => {
            if savepoint_open.get() {
                undo_savepoint(conn);
            }
            let what = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a non-text panic".to_string());
            RecordOutcome::Failed(format!("panicked ({what})"))
        }
    }
}

/// Roll the savepoint back and drop it (best effort; a failure is logged).
fn undo_savepoint(conn: &Connection) {
    if let Err(e) = conn.execute_batch(&format!("ROLLBACK TO {SAVEPOINT}; RELEASE {SAVEPOINT};")) {
        eprintln!("run times: the savepoint could not be rolled back: {e}");
    }
}

/// The row as [`record_body`] reads it.
struct RowFacts {
    status: String,
    remote: bool,
    job_dir: Option<String>,
    wall_time: Option<f64>,
    started_at: Option<i64>,
    completed_at: Option<i64>,
}

fn record_body(
    conn: &Connection,
    job_id: &str,
    decide: &impl Fn(&RunEvidence) -> Decision,
    savepoint_open: &Cell<bool>,
) -> Result<RecordOutcome, AppError> {
    // The stored laptop times as epochs through SQLite (the one date engine); a value that is not a
    // time reads as NULL.
    let row = conn
        .query_row(
            "SELECT status, remote_host IS NOT NULL, job_dir, wall_time, \
                    CAST(strftime('%s', started_at) AS INTEGER), CAST(strftime('%s', completed_at) AS INTEGER) \
             FROM jobs WHERE id = ?1",
            params![job_id],
            |r| {
                Ok(RowFacts {
                    status: r.get(0)?,
                    remote: r.get(1)?,
                    job_dir: r.get(2)?,
                    wall_time: r.get(3)?,
                    started_at: r.get(4)?,
                    completed_at: r.get(5)?,
                })
            },
        )
        .optional()?;
    let Some(row) = row else { return Ok(RecordOutcome::NotTerminal) };
    let status = JobStatus::from_db(&row.status)?;
    if !status.is_terminal() {
        return Ok(RecordOutcome::NotTerminal);
    }

    let dir = row.job_dir.as_deref().map(Path::new);
    let started_bytes = match (row.remote, dir) {
        (true, Some(dir)) => read_started(&dir.join(".started"))?,
        _ => None,
    };
    let exit_mtime = match dir {
        Some(dir) => exit_code_mtime(&dir.join(".exit_code"))?,
        None => None,
    };
    // ORCA's own run time: the stored value, else the bounded tail of `output.out` (rule #5) — read
    // only when there is an end to check.
    let total_s = match (row.wall_time, exit_mtime, dir) {
        (Some(total), _, _) => Some(total),
        (None, Some(_), Some(dir)) => read_tail(&dir.join("output.out"), RESULT_TAIL_BYTES).ok().and_then(|tail| extract_wall_time(&tail)),
        _ => None,
    };
    let side = if row.remote {
        RunSide::Remote { started: started_bytes.as_deref() }
    } else {
        RunSide::Local { started_at: row.started_at, completed_at: row.completed_at }
    };

    match decide(&RunEvidence { side, exit_mtime, total_s }) {
        Decision::NoPair(why) => Ok(RecordOutcome::NoPair(why)),
        Decision::Pair { start, end, clock, withheld } => {
            conn.execute_batch(&format!("SAVEPOINT {SAVEPOINT};"))?;
            savepoint_open.set(true);
            match write_pair(conn, job_id, start, end, clock) {
                Ok(()) => {
                    conn.execute_batch(&format!("RELEASE {SAVEPOINT};"))?;
                    savepoint_open.set(false);
                    Ok(RecordOutcome::Written { end: end.is_some(), withheld })
                }
                Err(e) => {
                    undo_savepoint(conn);
                    savepoint_open.set(false);
                    Err(e)
                }
            }
        }
    }
}

/// The one UPDATE of the three columns, and its post-condition (rule #9, in our terms): the row reads
/// back as exactly the epochs and the clock asked for. The caller rolls the savepoint back on `Err`.
fn write_pair(conn: &Connection, job_id: &str, start: i64, end: Option<i64>, clock: RunClock) -> Result<(), AppError> {
    let written = conn.execute(
        "UPDATE jobs SET run_started_at = datetime(?2, 'unixepoch'), run_ended_at = datetime(?3, 'unixepoch'), \
         run_clock = ?4 WHERE id = ?1",
        params![job_id, start, end, clock.as_str()],
    )?;
    if written != 1 {
        return Err(AppError::Internal(format!("the run-time write matched {written} rows")));
    }
    let back: (Option<i64>, Option<i64>, Option<String>) = conn.query_row(
        "SELECT CAST(strftime('%s', run_started_at) AS INTEGER), CAST(strftime('%s', run_ended_at) AS INTEGER), run_clock \
         FROM jobs WHERE id = ?1",
        params![job_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let want = (Some(start), end, Some(clock.as_str().to_string()));
    if back != want {
        return Err(AppError::Internal(format!("the run times read back as {back:?}, not {want:?}")));
    }
    Ok(())
}

/// The laptop copy's `.started`, at most [`STARTED_MAX_BYTES`] + 1 bytes (a longer file is not a
/// marker and fails the parse). `None` when there is none; another read error is an `Err`.
fn read_started(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    match std::fs::File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take(STARTED_MAX_BYTES + 1).read_to_end(&mut bytes)?;
            Ok(Some(bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `.exit_code`'s mtime. `None` when there is none; another error is an `Err`.
fn exit_code_mtime(path: &Path) -> Result<Option<SystemTime>, AppError> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(meta.modified()?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// A stored pair's duration in seconds as the MCP tools serve it (`run_s`, o28 item 6): `end − start`
/// through SQLite (the one date engine), `None` unless both ends are set, and `None` outside
/// `0..=`[`RUN_S_SHOWN_MAX`].
pub(crate) fn run_s_conn(conn: &Connection, start: Option<&str>, end: Option<&str>) -> Result<Option<i64>, AppError> {
    let (Some(start), Some(end)) = (start, end) else { return Ok(None) };
    let seconds: Option<i64> = conn.query_row(
        "SELECT CAST(strftime('%s', ?2) AS INTEGER) - CAST(strftime('%s', ?1) AS INTEGER)",
        params![start, end],
        |r| r.get(0),
    )?;
    Ok(seconds.filter(|s| (0..=RUN_S_SHOWN_MAX).contains(s)))
}

#[cfg(test)]
mod tests;
