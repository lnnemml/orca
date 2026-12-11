//! The startup backfill of job sources (ADR-031 §7, F5): one pass, [`backfill_sources_conn`], over
//! the jobs created before the writers existed. `lib.rs` runs it at app start through
//! [`backfill_on_startup`], between `init_db` and `app.manage`, on the setup connection, behind the
//! `lineage_backfill` settings key: the pass runs until one run completes, and never again after.
//!
//! **No ref is ever stored unchecked** (D4, F5). The pass writes only **Recorded** stamps, only
//! where all three columns are NULL, and only through [`write_backfilled_stamp_conn`]; everything
//! else leaves the job None and is counted, never noted (nothing was claimed and refused at a create,
//! so no note is invented):
//!
//! - **Re-opt children** (the v15 pair): the claim `job:<ensemble>/goat:<index>` goes through the
//!   check a new create runs ([`stamp_for`](super::stamp_for)'s body): the ensemble member is resolved
//!   from the GOAT job's directory and compared with the child's own `* xyz` block within 1e-6 Å.
//! - **MCP jobs**: the `source` of the lowest-id `create_job` audit row of the job with a
//!   `proposed`/`submitted` disposition and JSON-object args holding a string `source` — step A's row,
//!   not step C's later duplicate, not the reconciliation's `{"outcome_of":"reconciliation"}`. That
//!   ref was coordinate-checked at its create by the assembly's re-parse; the pass restores the record
//!   of that check. It goes through `SourceRef::parse` and the canonical `Display`; a value the
//!   audit's `clip` cut ends in `…` and does not parse.
//!
//! **It never fails.** An `Err` for one job (the canonical-format assertion, a DB read or write) is
//! logged to stderr with the job id and counted; the job stays None and the pass goes on. It returns
//! its counts (one stderr line too); `completed` is false only when a part could not list its rows,
//! and the marker is set only after a completed run.

use rusqlite::{params, Connection};

use super::{reopt_claim, stamp_for_with_step, LineageRef, RefusedAt, SourceStamp};
use crate::commands::settings::set_setting_conn;
use crate::error::AppError;
use crate::mcp::resolve::SourceRef;

/// The settings key that marks the startup pass done (§7). Set only after a run whose report says
/// `completed`; any value means done.
pub(crate) const LINEAGE_BACKFILL_KEY: &str = "lineage_backfill";

/// The value [`backfill_on_startup`] writes under [`LINEAGE_BACKFILL_KEY`].
const MARKER_DONE: &str = "completed";

/// The startup pass behind its marker (§7), as `lib.rs` calls it on the setup connection:
/// - the marker is set → nothing runs, `None`;
/// - otherwise [`backfill_sources_conn`] runs once and its report is returned; the marker is set
///   **only when the report says `completed`**, so a run that could not list a part's rows runs
///   again at the next start (the pass is idempotent: a re-run only re-checks what is still None).
///
/// **It never fails and never blocks startup.** A marker that cannot be read is logged and the pass
/// runs anyway (it is idempotent, so a spurious re-run costs only the file reads); a marker that
/// cannot be written is logged and the next start runs the pass again. The pass itself writes only
/// through [`write_backfilled_stamp_conn`].
///
/// **A panic is contained** (L3 verifier MED): the pass parses third-party files (GOAT ensembles,
/// MCP audit args), and a panic escaping into Tauri's `setup` would abort every launch — and, the
/// marker being set only after a completed run, every launch after it. The **whole pass** runs under
/// `catch_unwind`, not each row: a panic ends the pass, is logged, leaves the marker unset and returns
/// `None`, and setup goes on. Whole-pass rather than per-row because a run that panicked has not
/// completed — it must not be marked done — and the rows stamped before the panic are each a checked
/// Recorded write already committed (the pass opens no transaction), so stopping loses nothing the
/// next start does not redo. Should the connection be left inside a transaction, it is rolled back,
/// so `app.manage` gets a usable connection.
pub(crate) fn backfill_on_startup(conn: &Connection) -> Option<BackfillReport> {
    backfill_on_startup_with(conn, backfill_sources_conn)
}

/// [`backfill_on_startup`] with the pass injected — the seam the panic-containment test uses.
fn backfill_on_startup_with(conn: &Connection, pass: impl FnOnce(&Connection) -> BackfillReport) -> Option<BackfillReport> {
    let marked = conn.query_row("SELECT 1 FROM settings WHERE key = ?1", [LINEAGE_BACKFILL_KEY], |_| Ok(()));
    match marked {
        Ok(()) => return None,
        Err(rusqlite::Error::QueryReturnedNoRows) => {}
        Err(e) => eprintln!("lineage backfill: the `{LINEAGE_BACKFILL_KEY}` marker could not be read ({e}); running the pass"),
    }
    let report = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pass(conn))) {
        Ok(report) => report,
        Err(payload) => {
            let what = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a non-text panic".to_string());
            eprintln!("lineage backfill: the pass panicked ({what}); the `{LINEAGE_BACKFILL_KEY}` marker is not set, startup goes on");
            if !conn.is_autocommit() {
                if let Err(e) = conn.execute_batch("ROLLBACK") {
                    eprintln!("lineage backfill: the open transaction could not be rolled back: {e}");
                }
            }
            return None;
        }
    };
    if report.completed {
        if let Err(e) = set_setting_conn(conn, LINEAGE_BACKFILL_KEY, MARKER_DONE) {
            eprintln!("lineage backfill: the `{LINEAGE_BACKFILL_KEY}` marker could not be set ({e}); the pass runs again at the next start");
        }
    } else {
        eprintln!("lineage backfill: the run did not complete; the `{LINEAGE_BACKFILL_KEY}` marker is not set, so it runs again at the next start");
    }
    Some(report)
}

/// What the re-opt part did, one count per child it looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReoptCounts {
    /// Checked equal to the ensemble member: Recorded.
    pub recorded: usize,
    /// The claim did not resolve to atoms — the GOAT directory is gone or remote-only, the source
    /// did not end in success, the member does not exist — or the index is negative (not a 0-based
    /// index). Left None.
    pub unreadable: usize,
    /// The member resolved and the child's input is not it (or has no readable `* xyz` block).
    /// Left None.
    pub non_match: usize,
    /// An `Err` (logged): the row did not read, the canonical-format assertion failed, or the write
    /// failed. Left None.
    pub errors: usize,
}

/// What the MCP part did, one count per job it looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct McpCounts {
    /// Recorded from the audit's `source`.
    pub recorded: usize,
    /// Of `recorded`: the source job no longer exists, so the ref is kept with a NULL id (§6).
    pub source_deleted: usize,
    /// No row held JSON-object args with a string `source`, and at least one row's args were not a
    /// JSON object (an `args` the audit cut, `…[cut]`). Left None.
    pub not_json: usize,
    /// Every row's args were a JSON object without a string `source` (the reconciliation's
    /// `{"outcome_of":"reconciliation"}`). Left None.
    pub no_source: usize,
    /// The selected `source` does not parse as a ref (a value `clip` cut ends in `…`). Left None.
    pub unparsable: usize,
    /// An `Err` (logged). Left None.
    pub errors: usize,
}

/// The pass's counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BackfillReport {
    /// Both parts listed their rows. False only when a listing query failed (logged); L3 sets the
    /// `lineage_backfill` marker only after a completed run.
    pub completed: bool,
    pub reopt: ReoptCounts,
    pub mcp: McpCounts,
}

/// Write a backfilled stamp (§7): an UPDATE that takes a [`SourceStamp`], writes only a
/// **Recorded** one (anything else is an internal error: the pass never writes Unrecorded or None),
/// and only where all three columns are NULL — so the pass is idempotent and never rewrites a stamp.
/// The columns come from [`SourceStamp::columns`] (a non-canonical ref or a foreign id refuses), and
/// `source_job_id` is written only if that job exists (a deleted source keeps the ref with a NULL id,
/// never a 787). A ref naming the job itself refuses: the chain stays acyclic (§1). `Ok(true)` when
/// the row was stamped, `Ok(false)` when it already had a stamp (or does not exist).
pub(crate) fn write_backfilled_stamp_conn(conn: &Connection, job_id: &str, stamp: &SourceStamp) -> Result<bool, AppError> {
    if !matches!(stamp, SourceStamp::Recorded { .. }) {
        return Err(AppError::Internal(format!("the backfill writes only a Recorded stamp, not {stamp:?}")));
    }
    let columns = stamp.columns()?;
    if columns.source_job_id.as_deref() == Some(job_id) {
        return Err(AppError::Internal(format!("job `{job_id}` cannot be its own source")));
    }
    let changed = conn.execute(
        "UPDATE jobs SET source_ref = ?2, source_job_id = (SELECT s.id FROM jobs s WHERE s.id = ?3) \
         WHERE id = ?1 AND source_ref IS NULL AND source_job_id IS NULL AND source_note IS NULL",
        params![job_id, columns.source_ref, columns.source_job_id],
    )?;
    Ok(changed == 1)
}

/// The one startup pass (§7): the re-opt children, then the MCP jobs. Never fails; see the module
/// doc. Prints one stderr line with the counts.
pub fn backfill_sources_conn(conn: &Connection) -> BackfillReport {
    let mut report = BackfillReport { completed: true, ..BackfillReport::default() };
    match backfill_reopt(conn, &mut report.reopt) {
        Ok(()) => {}
        Err(e) => {
            report.completed = false;
            eprintln!("lineage backfill: the re-opt children could not be listed: {e}");
        }
    }
    match backfill_mcp(conn, &mut report.mcp) {
        Ok(()) => {}
        Err(e) => {
            report.completed = false;
            eprintln!("lineage backfill: the MCP jobs could not be listed: {e}");
        }
    }
    let (r, m) = (report.reopt, report.mcp);
    eprintln!(
        "lineage backfill: completed={}; re-opt recorded={} unreadable={} non_match={} errors={}; \
         mcp recorded={} (source deleted {}) not_json={} no_source={} unparsable={} errors={}",
        report.completed,
        r.recorded,
        r.unreadable,
        r.non_match,
        r.errors,
        m.recorded,
        m.source_deleted,
        m.not_json,
        m.no_source,
        m.unparsable,
        m.errors
    );
    report
}

/// One unstamped re-opt child, as listed.
struct ReoptChild {
    id: String,
    input: String,
    ensemble_id: String,
    index: i64,
}

/// The re-opt part. `Err` only when the listing itself fails; every per-row failure is counted.
fn backfill_reopt(conn: &Connection, counts: &mut ReoptCounts) -> Result<(), AppError> {
    let rows: Vec<rusqlite::Result<ReoptChild>> = {
        let mut stmt = conn.prepare(
            "SELECT id, input_content, source_ensemble_job_id, source_conformer_index FROM jobs \
             WHERE source_ensemble_job_id IS NOT NULL AND source_conformer_index IS NOT NULL \
               AND source_ref IS NULL AND source_job_id IS NULL AND source_note IS NULL \
             ORDER BY rowid",
        )?;
        let rows = stmt
            .query_map([], |r| Ok(ReoptChild { id: r.get(0)?, input: r.get(1)?, ensemble_id: r.get(2)?, index: r.get(3)? }))?
            .collect();
        rows
    };
    for row in rows {
        let child = match row {
            Ok(child) => child,
            Err(e) => {
                counts.errors += 1;
                eprintln!("lineage backfill: a re-opt child did not read: {e}");
                continue;
            }
        };
        // The claim a new create makes (`create_reopt_job`); a negative index is not one.
        let Ok(claimed) = reopt_claim(&child.ensemble_id, child.index) else {
            counts.unreadable += 1;
            continue;
        };
        match stamp_for_with_step(conn, &claimed, &child.input) {
            Ok((stamp @ SourceStamp::Recorded { .. }, _)) => match write_backfilled_stamp_conn(conn, &child.id, &stamp) {
                Ok(true) => counts.recorded += 1,
                Ok(false) => {
                    counts.errors += 1;
                    eprintln!("lineage backfill: re-opt child `{}` was stamped under the pass", child.id);
                }
                Err(e) => {
                    counts.errors += 1;
                    eprintln!("lineage backfill: re-opt child `{}`: {e}", child.id);
                }
            },
            Ok((_, Some(RefusedAt::Resolve))) => counts.unreadable += 1,
            Ok((_, Some(RefusedAt::Compare))) => counts.non_match += 1,
            Ok((stamp, None)) => {
                counts.errors += 1;
                eprintln!("lineage backfill: re-opt child `{}`: a non-Recorded stamp with no refusing step: {stamp:?}", child.id);
            }
            Err(e) => {
                counts.errors += 1;
                eprintln!("lineage backfill: re-opt child `{}`: {e}", child.id);
            }
        }
    }
    Ok(())
}

/// What a job's qualifying audit rows hold.
enum AuditSource {
    /// The lowest-id row's string `source`.
    Source(String),
    /// No JSON-object args with a string `source`; some args were not a JSON object.
    NotJson,
    /// Every args a JSON object without a string `source`.
    NoSource,
}

/// The `source` of the lowest-id qualifying row: `rows` are a job's `create_job` audit args with a
/// `proposed`/`submitted` disposition, in id order.
fn audit_source(rows: &[String]) -> AuditSource {
    let mut saw_not_json = false;
    for args in rows {
        match serde_json::from_str::<serde_json::Value>(args) {
            Ok(serde_json::Value::Object(o)) => {
                if let Some(serde_json::Value::String(source)) = o.get("source") {
                    return AuditSource::Source(source.clone());
                }
            }
            _ => saw_not_json = true,
        }
    }
    if saw_not_json {
        AuditSource::NotJson
    } else {
        AuditSource::NoSource
    }
}

/// The MCP part. `Err` only when the listing itself fails; every per-job failure is counted.
fn backfill_mcp(conn: &Connection, counts: &mut McpCounts) -> Result<(), AppError> {
    let ids: Vec<rusqlite::Result<String>> = {
        let mut stmt = conn.prepare(
            "SELECT j.id FROM jobs j \
             WHERE j.source_ref IS NULL AND j.source_job_id IS NULL AND j.source_note IS NULL \
               AND EXISTS (SELECT 1 FROM mcp_audit a WHERE a.tool = 'create_job' AND a.job_id = j.id \
                           AND a.disposition IN ('proposed', 'submitted')) \
             ORDER BY j.rowid",
        )?;
        let ids = stmt.query_map([], |r| r.get(0))?.collect();
        ids
    };
    for id in ids {
        let id = match id {
            Ok(id) => id,
            Err(e) => {
                counts.errors += 1;
                eprintln!("lineage backfill: an MCP job did not read: {e}");
                continue;
            }
        };
        if let Err(e) = backfill_one_mcp(conn, &id, counts) {
            counts.errors += 1;
            eprintln!("lineage backfill: MCP job `{id}`: {e}");
        }
    }
    Ok(())
}

/// One MCP job; an `Err` is counted by the caller.
fn backfill_one_mcp(conn: &Connection, id: &str, counts: &mut McpCounts) -> Result<(), AppError> {
    let rows: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT args FROM mcp_audit WHERE tool = 'create_job' AND job_id = ?1 \
               AND disposition IN ('proposed', 'submitted') ORDER BY id",
        )?;
        let rows = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        rows
    };
    let source = match audit_source(&rows) {
        AuditSource::Source(source) => source,
        AuditSource::NotJson => {
            counts.not_json += 1;
            return Ok(());
        }
        AuditSource::NoSource => {
            counts.no_source += 1;
            return Ok(());
        }
    };
    let Ok(parsed) = SourceRef::parse(&source) else {
        counts.unparsable += 1;
        return Ok(());
    };
    let stamp = SourceStamp::recorded(&LineageRef::Mcp(parsed))?;
    if !write_backfilled_stamp_conn(conn, id, &stamp)? {
        return Err(AppError::Internal("the job was stamped under the pass".into()));
    }
    counts.recorded += 1;
    if let SourceStamp::Recorded { source_job_id: Some(_), .. } = &stamp {
        let written: Option<String> = conn.query_row("SELECT source_job_id FROM jobs WHERE id = ?1", [id], |r| r.get(0))?;
        if written.is_none() {
            counts.source_deleted += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
