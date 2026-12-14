//! Re-parse of existing jobs (W1-P Part B, Anton 2026-12-05): a job's stored results are re-derived
//! with the current parser, one job at a time, on Anton's trigger. **No automatic pass at startup.**
//!
//! Two entry points share one per-job core, [`reparse_one_conn`]:
//! - **per job** — `reparse_job` (the job detail's "Re-parse results" button, `commands::jobs`);
//! - **bulk** — [`list_stale_parse_jobs`] (read-only: which jobs are stale, and why) and
//!   [`reparse_stale_jobs`] (re-parse each of them, returning one [`ReparseOutcome`] per job).
//!
//! **The status transition** is the one the poller's post-completion parse applies
//! (`local_backend::parse_results_after_completion`): `Parsed` → `parsed` + the authoritative
//! energy; `ParseFailed` → stays `completed`, the reason recorded; `NoArtifact` → `completed`. A
//! re-parse adds what the poller never needs, because it starts from a row that may already hold a
//! stale verdict: on `Parsed` and on `NoArtifact` it retires a recorded results-parse failure (the
//! reason is no longer true — a SOLVATOR job now routed past the single-structure parse ends
//! `completed` without its old "27 vs 75" error).
//!
//! **Only the parse-failure line of `error_message` is ours.** The message can carry other text —
//! the remote poller appends `poller::ENDED_FIRST_NOTE` on its own line after the parse. Every arm
//! touches only the line(s) starting with [`RESULTS_PARSE_FAILED_PREFIX`] and keeps every other line
//! byte for byte ([`error_message_with_parse_failure`]): a success or `NoArtifact` removes the
//! prefixed line, a new failure replaces it in place (or is put first when there was none — the
//! poller's order).
//!
//! **No downgrade (the rule).** A job that is `parsed` and whose re-parse now fails, or now stores
//! nothing (a job type the current parser routes away, or no `.property.txt`), is NOT moved back to
//! `completed`: its previous results row, status, energy and error are kept untouched, and the reason
//! is reported in its outcome ([`ReparseResult::KeptPreviousParseFailed`] /
//! [`ReparseResult::KeptPreviousNoResult`]). A parser regression must be seen, never silently applied
//! to Anton's stored results.
//!
//! **Transactional per job.** Each job's re-parse runs inside its own transaction; anything but a
//! clean `Parsed` rolls it back, so a results row is never replaced by one that failed its read-back
//! and never deleted when it cannot be replaced. Then (outside it) a `completed` job's failure
//! reason is recorded. Idempotent: re-running over the same jobs gives the same rows.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::jobs::{get_job_conn, set_job_energy_conn, update_job_status_conn};
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::models::job::JobStatus;
use crate::results::{
    parse_and_store, results_parse_failed_message, stored_final_energy, ParseOutcome,
    PARSER_VERSION, RESULTS_PARSE_FAILED_PREFIX,
};

/// Why a job is listed as stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StaleReason {
    /// Its stored results were written by an older parser (`results.parser_version` <
    /// [`PARSER_VERSION`]).
    OldParserVersion,
    /// A `completed` job carrying a recorded results-parse failure (no current results row).
    ParseFailed,
}

/// One job the bulk re-parse would touch.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StaleJob {
    pub job_id: String,
    pub title: String,
    pub status: JobStatus,
    pub reason: StaleReason,
    /// The parser version of the stored results row; `None` when the job has no row.
    pub stored_parser_version: Option<u32>,
    pub error_message: Option<String>,
    /// Whether the job's directory exists on this machine. A job without it is listed (so it is
    /// seen) but skipped by the re-parse — there is nothing to read.
    pub dir_present: bool,
}

/// The read-only answer of [`list_stale_parse_jobs`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StaleScan {
    /// The current [`PARSER_VERSION`] the stored rows are compared against.
    pub parser_version: u32,
    pub jobs: Vec<StaleJob>,
}

/// What one job's re-parse did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReparseResult {
    /// Parsed and stored with the current parser; the job is `parsed`, a stale failure cleared.
    Parsed,
    /// Nothing for the single-structure parse (GOAT, SOLVATOR, no `.property.txt`): the job is
    /// `completed` with no results-parse error.
    NoArtifact,
    /// The parse failed on a job that was not `parsed`: it stays `completed`, the reason recorded.
    Failed,
    /// The job was `parsed` and its re-parse FAILED: nothing changed (no downgrade); the parse
    /// failure is in [`ReparseOutcome::error`].
    KeptPreviousParseFailed,
    /// The job was `parsed` and the current parser stores NO results for it — a job type it now
    /// routes away (GOAT, SOLVATOR) or no `input.property.txt` in the directory: nothing changed (no
    /// downgrade); which of the two is in [`ReparseOutcome::error`]. Not a failure.
    KeptPreviousNoResult,
    /// Not attempted (no job directory on this machine, or a status that is not re-parsed);
    /// nothing changed.
    Skipped,
    /// The re-parse itself raised an error (a database error, or the database lock failed); its
    /// transaction rolled back, so nothing changed for this job.
    Error,
}

/// `existing` (a job's `error_message`) with its results-parse failure line(s) — the lines starting
/// with [`RESULTS_PARSE_FAILED_PREFIX`] — replaced by `failure` (a whole prefixed line, see
/// `results_parse_failed_message`) or removed when `failure` is `None`. Every other line is kept
/// byte for byte and in order. The new failure line takes the first old one's place, or goes first
/// when there was none (the poller writes the failure, then appends its note). An empty result is
/// `None`. Pure.
pub(crate) fn error_message_with_parse_failure(existing: Option<&str>, failure: Option<&str>) -> Option<String> {
    let mut lines: Vec<&str> = Vec::new();
    let mut placed = false;
    for line in existing.map(|m| m.split('\n')).into_iter().flatten() {
        if line.starts_with(RESULTS_PARSE_FAILED_PREFIX) {
            if let (Some(f), false) = (failure, placed) {
                lines.push(f);
                placed = true;
            }
        } else {
            lines.push(line);
        }
    }
    if let (Some(f), false) = (failure, placed) {
        lines.insert(0, f);
    }
    let joined = lines.join("\n");
    (!joined.is_empty()).then_some(joined)
}

/// Write `error_message` (`None` → NULL).
fn set_error_message_conn(conn: &Connection, id: &str, message: Option<&str>) -> Result<(), AppError> {
    conn.execute("UPDATE jobs SET error_message = ?1 WHERE id = ?2", params![message, id])?;
    Ok(())
}

/// One job's outcome, reported for every job the bulk run looked at.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReparseOutcome {
    pub job_id: String,
    pub title: String,
    pub old_status: JobStatus,
    pub new_status: JobStatus,
    pub result: ReparseResult,
    /// The parse failure, or why the job was skipped / kept; `None` on `Parsed` and `NoArtifact`.
    pub error: Option<String>,
}

/// The `reparse:progress` event payload: job `done` of `total` has just finished (1-based).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReparseProgress {
    pub done: usize,
    pub total: usize,
    pub job_id: String,
    pub title: String,
}

/// The statuses a re-parse acts on: the two a finished, successful calculation can hold. A
/// `failed` / `cancelled` / `lost` calculation is never promoted by a parse (the poller never
/// parses one either), and a live job is the poller's.
fn is_reparsable(status: JobStatus) -> bool {
    matches!(status, JobStatus::Completed | JobStatus::Parsed)
}

/// The stale jobs, oldest first: `parsed`/`completed` jobs whose stored results come from an older
/// parser, plus `completed` jobs whose recorded error has a results-parse failure line. **Read-only** —
/// it writes nothing (the dry run Anton sees before he triggers the re-parse).
pub(crate) fn list_stale_jobs_conn(conn: &Connection) -> Result<StaleScan, AppError> {
    let mut stmt = conn.prepare(
        "SELECT j.id, j.title, j.status, j.job_dir, j.error_message, r.parser_version
           FROM jobs j LEFT JOIN results r ON r.job_id = j.id
          WHERE j.status IN ('completed', 'parsed')
            AND ((r.parser_version IS NOT NULL AND r.parser_version < ?1)
                 OR (j.status = 'completed'
                     AND instr(char(10) || j.error_message, char(10) || ?2) > 0))
          ORDER BY j.created_at, j.id",
    )?;
    // `instr` over "\n" + message finds a line that STARTS with the prefix, whatever its position.
    let rows = stmt.query_map(params![PARSER_VERSION, RESULTS_PARSE_FAILED_PREFIX], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, Option<u32>>(5)?,
        ))
    })?;
    let mut jobs = Vec::new();
    for row in rows {
        let (job_id, title, status, job_dir, error_message, stored_parser_version) = row?;
        let reason = match stored_parser_version {
            Some(v) if v < PARSER_VERSION => StaleReason::OldParserVersion,
            _ => StaleReason::ParseFailed,
        };
        jobs.push(StaleJob {
            job_id,
            title,
            status: JobStatus::from_db(&status)?,
            reason,
            stored_parser_version,
            error_message,
            dir_present: job_dir.as_deref().is_some_and(|d| Path::new(d).is_dir()),
        });
    }
    Ok(StaleScan { parser_version: PARSER_VERSION, jobs })
}

/// Re-parse job `job_id` with the current parser and apply the status transition (module docs):
/// the one core of the per-job button and the bulk run. Errors only on a database error (with this
/// job's transaction rolled back); every parse outcome is an `Ok` outcome.
pub(crate) fn reparse_one_conn(conn: &Connection, job_id: &str) -> Result<ReparseOutcome, AppError> {
    let job = get_job_conn(conn, job_id)?;
    let old = job.status;
    let outcome = |result, new_status, error: Option<String>| ReparseOutcome {
        job_id: job.id.clone(),
        title: job.title.clone(),
        old_status: old,
        new_status,
        result,
        error,
    };
    if !is_reparsable(old) {
        return Ok(outcome(ReparseResult::Skipped, old, Some(format!("status `{}` is not re-parsed", old.as_str()))));
    }
    let Some(dir) = job.job_dir.as_deref().filter(|d| Path::new(d).is_dir()) else {
        let why = match &job.job_dir {
            Some(d) => format!("job directory not on this machine: {d}"),
            None => "no job directory recorded".to_string(),
        };
        return Ok(outcome(ReparseResult::Skipped, old, Some(why)));
    };

    // Only the results-parse failure line of the message is ours (module docs); `without_failure`
    // is the message with that line retired, every other line kept.
    let old_message = job.error_message.as_deref();
    let without_failure = error_message_with_parse_failure(old_message, None);

    // Everything the parse writes (the results row) happens inside this transaction; dropping it
    // without `commit` rolls it back.
    let tx = conn.unchecked_transaction()?;
    match parse_and_store(&tx, job_id, dir, &job.input_content) {
        ParseOutcome::Parsed => {
            update_job_status_conn(&tx, job_id, JobStatus::Parsed.as_str())?;
            // The authoritative energy, exactly as the post-completion parse writes it (ADR-012).
            if let Some(e) = stored_final_energy(&tx, job_id) {
                set_job_energy_conn(&tx, job_id, e)?;
            }
            if without_failure.as_deref() != old_message {
                set_error_message_conn(&tx, job_id, without_failure.as_deref())?;
            }
            tx.commit()?;
            Ok(outcome(ReparseResult::Parsed, JobStatus::Parsed, None))
        }
        // No downgrade: a `parsed` job keeps its row, status and error untouched.
        ParseOutcome::ParseFailed(msg) if old == JobStatus::Parsed => {
            drop(tx);
            Ok(outcome(ReparseResult::KeptPreviousParseFailed, old, Some(format!("parse failed: {msg}; previous results kept"))))
        }
        ParseOutcome::NoArtifact if old == JobStatus::Parsed => {
            drop(tx);
            let why = if Path::new(dir).join("input.property.txt").exists() {
                "the current parser stores no results for this job type (routed away); previous results kept"
            } else {
                "no `input.property.txt` in the job directory; previous results kept"
            };
            Ok(outcome(ReparseResult::KeptPreviousNoResult, old, Some(why.into())))
        }
        ParseOutcome::ParseFailed(msg) => {
            drop(tx);
            let failure = results_parse_failed_message(&msg);
            let message = error_message_with_parse_failure(old_message, Some(&failure));
            set_error_message_conn(conn, job_id, message.as_deref())?;
            Ok(outcome(ReparseResult::Failed, JobStatus::Completed, Some(msg)))
        }
        ParseOutcome::NoArtifact => {
            drop(tx);
            if without_failure.as_deref() != old_message {
                set_error_message_conn(conn, job_id, without_failure.as_deref())?;
            }
            Ok(outcome(ReparseResult::NoArtifact, JobStatus::Completed, None))
        }
    }
}

/// The bulk re-parse over a connection source: list the stale jobs under one lock, then re-parse
/// them one by one, taking the lock per job (a long run never holds the database for the whole
/// pass), calling `progress` after each job (k of N). A job's database error becomes its
/// [`ReparseResult::Error`] outcome and the run goes on. **A lock that fails mid-run stops the
/// run** (a poisoned lock does not recover): that job's outcome is `Error`, every job after it is
/// `Skipped` ("the run stopped"), and the outcomes so far — of jobs already committed — are returned,
/// never lost to an `Err`. Only a lock or list failure BEFORE any job ran is an `Err`.
pub(crate) fn reparse_stale_jobs_with<G, L, P>(mut lock: L, mut progress: P) -> Result<Vec<ReparseOutcome>, AppError>
where
    G: std::ops::Deref<Target = Connection>,
    L: FnMut() -> Result<G, AppError>,
    P: FnMut(&ReparseProgress, &ReparseOutcome),
{
    let stale = {
        let conn = lock()?;
        list_stale_jobs_conn(&*conn)?
    };
    let total = stale.jobs.len();
    let mut outcomes = Vec::with_capacity(total);
    let mut stopped: Option<String> = None;
    for (k, job) in stale.jobs.into_iter().enumerate() {
        let not_run = |result, error: String| ReparseOutcome {
            job_id: job.job_id.clone(),
            title: job.title.clone(),
            old_status: job.status,
            new_status: job.status,
            result,
            error: Some(error),
        };
        let outcome = if let Some(why) = &stopped {
            not_run(ReparseResult::Skipped, format!("not attempted: the run stopped ({why})"))
        } else {
            match lock() {
                Ok(conn) => reparse_one_conn(&*conn, &job.job_id)
                    .unwrap_or_else(|e| not_run(ReparseResult::Error, e.to_string())),
                Err(e) => {
                    let why = format!("the database lock failed: {e}");
                    stopped = Some(why.clone());
                    not_run(ReparseResult::Error, why)
                }
            }
        };
        let step = ReparseProgress { done: k + 1, total, job_id: job.job_id.clone(), title: job.title.clone() };
        progress(&step, &outcome);
        outcomes.push(outcome);
    }
    Ok(outcomes)
}

// --- Tauri commands ------------------------------------------------------------------------------

/// The event [`reparse_stale_jobs`] emits after each job, carrying a [`ReparseProgress`].
pub const REPARSE_PROGRESS_EVENT: &str = "reparse:progress";

/// The dry run: which jobs a bulk re-parse would touch, and why. Writes nothing.
#[tauri::command]
pub fn list_stale_parse_jobs(db: State<'_, DbState>) -> Result<StaleScan, AppError> {
    let conn = db.lock()?;
    list_stale_jobs_conn(&conn)
}

/// What the bulk run emits after ONE job: the progress event, and nothing else. **No per-job
/// `job:status`** (live gate 2026-12-05): each one made `App.tsx` re-read the queue and the MCP
/// grant panel re-read the grant and the whole job list (`list_jobs`, the DB lock); ~640 of them in
/// ~2 min queued hundreds of IPC calls against the run's own per-job lock and froze the window. None
/// is needed: a re-parse only moves a job between `completed` and `parsed`, which changes neither the
/// queue counts nor the grant panel's picker (`completed || parsed`), and every list re-reads on
/// mount. The decision is here, pure over an emitter, so a test pins it.
pub(crate) fn emit_after_job<E>(emit: &mut E, step: &ReparseProgress, _outcome: &ReparseOutcome)
where
    E: FnMut(&str, serde_json::Value),
{
    emit(REPARSE_PROGRESS_EVENT, serde_json::to_value(step).unwrap_or(serde_json::Value::Null));
}

/// One bulk run at a time: the flag a running bulk re-parse holds, reset when its guard drops (also
/// on a panic in the run). A second run while one holds it is refused with [`AppError::Conflict`].
static BULK_REPARSE_RUNNING: AtomicBool = AtomicBool::new(false);

/// The held claim on a run flag; dropping it releases the flag.
pub(crate) struct BulkRunGuard(&'static AtomicBool);

impl BulkRunGuard {
    /// Claim `flag` for a bulk re-parse, or refuse when a run already holds it.
    pub(crate) fn acquire(flag: &'static AtomicBool) -> Result<Self, AppError> {
        BulkRunGuard::acquire_or(flag, "a bulk re-parse is already running")
    }

    /// Claim `flag`, or refuse with [`AppError::Conflict`]`(refusal)` when a run already holds it —
    /// not queued. Each kind of run has its own static flag and its own message (the SI export and
    /// the code import share one, `si_export_run::SI_RUN_RUNNING`).
    pub(crate) fn acquire_or(flag: &'static AtomicBool, refusal: &str) -> Result<Self, AppError> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| BulkRunGuard(flag))
            .map_err(|_| AppError::Conflict(refusal.into()))
    }
}

impl Drop for BulkRunGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Re-parse every stale job (Anton's trigger, never automatic), off the IPC thread: a parse
/// streams outputs and may spawn `orca_2json`. One run at a time ([`BulkRunGuard`]). After each job
/// (the lock already released) it emits only [`REPARSE_PROGRESS_EVENT`] (k of N) — see
/// [`emit_after_job`] for why there is no per-job `job:status`.
#[tauri::command]
pub async fn reparse_stale_jobs(app: AppHandle) -> Result<Vec<ReparseOutcome>, AppError> {
    let guard = BulkRunGuard::acquire(&BULK_REPARSE_RUNNING)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let db = app.state::<DbState>();
        let mut emit = |name: &str, payload: serde_json::Value| {
            let _ = app.emit(name, payload);
        };
        reparse_stale_jobs_with(|| db.lock(), |step, o| emit_after_job(&mut emit, step, o))
    })
    .await
    .map_err(|e| AppError::Internal(format!("re-parse of stale jobs: the background task failed: {e}")))?
}

#[cfg(test)]
#[path = "reparse_tests.rs"]
mod tests;
