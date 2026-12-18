//! Anton retargets a Claude draft (ADR-027 M4d amendment; unit M4d): `retarget_mcp_draft` moves a
//! PROPOSED MCP draft to another **run target** and re-fits its `%maxcore` for it, so M4c's rule
//! still holds — a proposal runs where its `%maxcore` was fitted, or not at all.
//!
//! **Who may be retargeted** ([`retargetable`]): a `draft` with `origin = 'mcp'`, `mcp_state` NULL,
//! `mcp_target` non-NULL, and not an automatic retry. A user draft, a draft in step B, a non-draft, a
//! legacy draft (no stored target) and an automatic-retry draft are refused (`Conflict`). A draft
//! whose stored profile was deleted **is** allowed: that is a case the retarget fixes.
//!
//! **Where it may go** ([`check_run_target_conn`]): this machine, or a server profile that passes
//! `ssh_backend::run_target` — the check `persist_submit` makes, so a retarget never accepts a target
//! the submit would refuse for the profile's own reasons. The stored target itself is refused as a
//! no-op (`Invalid`); refreshing a stale `%maxcore` on the same target is not offered (M4c item 9).
//!
//! **Two phases.**
//! 1. [`plan_retarget_with`] computes, **holding no lock** after its one short read: the preflight
//!    cores (`mcp_maxcore`, `memory_verdict_for`) lock `DbState` themselves, and the mutex is not
//!    reentrant. They are reached through the [`RetargetWorld`] seam, so a test can prove no lock is
//!    held inside them. It refuses an input that does not read exactly one `%maxcore`, edits that one
//!    line through an edit function passed in (`apply_maxcore` in the app), and checks the edit with
//!    the pure post-condition [`check_maxcore_edit`] before anything is written.
//! 2. [`commit_retarget_conn`] writes, under the `DbState` lock, in **one** `BEGIN IMMEDIATE`
//!    transaction: the row re-read and re-checked (still retargetable, `mcp_target` and
//!    `input_content` still what phase 1 read — else "the draft changed while it was being
//!    retargeted; try again"); the new profile re-read and `run_target` re-run; then the input, the
//!    target, the reasons ([`retarget_reasons`]) and the `app:retarget` audit row; then the commit.
//!
//! **The reasons** (M4d item 4): every `P4` row is removed (it described the old target); one
//! `retarget` row is appended, "%maxcore <a> → <b>: Anton moved it from <from> to <to>[; was P4: …]",
//! whose `%maxcore` values come first and whose `; was P4: …` suffix alone is clipped so the message
//! fits [`REASON_MESSAGE_MAX_BYTES`]; a new `P4` follows when the new verdict is `Warns` or `Unknown`.
//! Every other row keeps its place (P1–P3, P5, a step-C `submit`, a reconciliation `interrupted`). P5
//! keeps naming Claude's request: Anton's Run is never charged. The draft stays PROPOSED; no grant is
//! touched.
//!
//! The command is `commands::mcp::retarget_mcp_draft`; the module page is
//! `wiki/modules/mcp-server.md`.

use std::path::Path;

use rusqlite::{params, Connection};
use serde::Serialize;

use super::audit::{append_audit_conn, AuditEntry, REASON_MESSAGE_MAX_BYTES};
use super::classify::{MemoryVerdict, ProposedReason, Target};
use super::grant::{begin_immediate, target_of, target_text};
use super::preflight::{mcp_maxcore, memory_verdict_for, McpMaxcore};
use super::steps::{reasons_json, requested_target, stored_reasons, McpReason, LEGACY_DRAFT_NOTE};
use super::tools::clip;
use crate::commands::jobs::get_job_conn;
use crate::commands::server_profiles::get_profile_conn;
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::memory::{maxcore_lines, read_maxcore};
use crate::models::job::{Job, JobOrigin, JobStatus};
use crate::poller::PollerSink;
use crate::ssh_backend::run_target;

/// The `tool` of a retarget's audit row: an app row, not an MCP call (the `app:auto_retry`
/// precedent). Experiment metrics filter `tool NOT LIKE 'app:%'`.
pub const RETARGET_TOOL: &str = "app:retarget";

/// The `row` of the reason a retarget appends.
pub const RETARGET_ROW: &str = "retarget";

/// A profile name in the `retarget` reason is clipped to this many (serialised) bytes: names have no
/// length bound, and the `%maxcore` values must survive any clip.
pub const NAME_MAX_BYTES: usize = 60;

/// A profile id in the `retarget` reason, clipped as defence only: the app mints v4 UUIDs (36 bytes),
/// and `create_job` takes a target of at most 64 bytes.
const ID_MAX_BYTES: usize = 64;

/// Phase 2's refusal when the row moved under phase 1.
pub const CHANGED_WHILE_RETARGETING: &str = "the draft changed while it was being retargeted; try again";

/// What the retarget needs beyond its row: the database, and the two preflight cores. The app's world
/// ([`AppRetargetWorld`]) calls `mcp_maxcore` and `memory_verdict_for`; a test world records whether
/// the database lock is free inside each callback, so a breach turns red instead of deadlocking.
pub trait RetargetWorld {
    fn db(&self) -> &DbState;
    /// The app's `%maxcore` on `target`. Called with no lock held.
    fn maxcore(&self, target: &Target) -> Result<McpMaxcore, AppError>;
    /// The memory verdict for `input` on `target`. Called with no lock held.
    fn verdict(&self, input: &str, target: &Target) -> Result<MemoryVerdict, AppError>;
}

/// The app's world: the real preflight over `/proc/meminfo` and the data dir.
pub struct AppRetargetWorld<'a> {
    pub db: &'a DbState,
    pub meminfo: &'a Path,
    pub data_dir: &'a Path,
}

impl RetargetWorld for AppRetargetWorld<'_> {
    fn db(&self) -> &DbState {
        self.db
    }

    fn maxcore(&self, target: &Target) -> Result<McpMaxcore, AppError> {
        mcp_maxcore(self.db, self.meminfo, self.data_dir, target)
    }

    fn verdict(&self, input: &str, target: &Target) -> Result<MemoryVerdict, AppError> {
        memory_verdict_for(self.db, self.meminfo, self.data_dir, input, target)
    }
}

/// What phase 1 computed, and what phase 2 compares against before it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetargetPlan {
    pub job_id: String,
    /// The stored target phase 1 read.
    pub from: Target,
    pub to: Target,
    /// The stored input phase 1 read, byte for byte.
    pub input_before: String,
    /// The input with its one `%maxcore` line re-fitted for `to` (checked by [`check_maxcore_edit`]).
    pub input_after: String,
    pub maxcore_before: u64,
    pub maxcore_after: u64,
    /// The memory verdict on `input_after` for `to`.
    pub verdict: MemoryVerdict,
}

/// What the command answers.
#[derive(Debug, Clone, Serialize)]
pub struct Retargeted {
    /// The job as committed.
    pub job: Job,
    /// The stored target before and after (`"local"` or a profile id).
    pub from: String,
    pub to: String,
    /// `%maxcore` before and after, MiB.
    pub maxcore_before: u64,
    pub maxcore_after: u64,
    /// The memory verdict on the new input for the new target.
    pub verdict: MemoryVerdict,
}

/// Whether `job` may be retargeted (M4d item 3); its stored target when it may. Every refusal is a
/// `Conflict`.
pub fn retargetable(job: &Job) -> Result<&str, AppError> {
    let refuse = |why: String| Err(AppError::Conflict(format!("job {} cannot be retargeted: {why}", job.id)));
    if job.origin != JobOrigin::Mcp {
        return refuse(format!("it is not Claude's draft (origin = {})", job.origin.as_str()));
    }
    if job.status != JobStatus::Draft {
        return refuse(format!("it is '{}'; only a draft can be retargeted", job.status.as_str()));
    }
    if job.mcp_state.is_some() {
        return refuse("Claude is submitting it".into());
    }
    if job.auto_retry {
        return refuse("it is an automatic retry, which runs where its original ran".into());
    }
    match job.mcp_target.as_deref() {
        Some(stored) => Ok(stored),
        None => refuse(LEGACY_DRAFT_NOTE.into()),
    }
}

/// `target` is a run target now: this machine always; a server profile that exists (`NotFound`
/// otherwise) and passes `ssh_backend::run_target`, the check `persist_submit` makes.
pub fn check_run_target_conn(conn: &Connection, target: &Target) -> Result<(), AppError> {
    match target {
        Target::Local => Ok(()),
        Target::Server { profile_id } => run_target(&get_profile_conn(conn, profile_id)?).map(|_| ()),
    }
}

/// The post-condition of the `%maxcore` edit (rule #9; M4d item 3), pure: `after` reads exactly
/// `%maxcore maxcore`, and `after` with its one `%maxcore` line removed is byte-equal to `before` with
/// its own `%maxcore` line removed, at the same line index (the line's own ending included). Lines are
/// cut at `\n` with their endings kept, so a changed `\r` anywhere is a change. `Err` says what broke.
pub fn check_maxcore_edit(before: &str, after: &str, maxcore: u64) -> Result<(), String> {
    match read_maxcore(after) {
        Ok(Some(v)) if v == maxcore => {}
        other => return Err(format!("the edited input reads %maxcore {other:?}, not {maxcore}")),
    }
    let at = |text: &str, which: &str| -> Result<usize, String> {
        match maxcore_lines(&text.lines().collect::<Vec<_>>()).as_slice() {
            [i] => Ok(*i),
            more => Err(format!("the {which} input has {} %maxcore lines, not one", more.len())),
        }
    };
    let (i, j) = (at(before, "stored")?, at(after, "edited")?);
    if i != j {
        return Err(format!("the %maxcore line moved from line {} to line {}", i + 1, j + 1));
    }
    let b: Vec<&str> = before.split_inclusive('\n').collect();
    let a: Vec<&str> = after.split_inclusive('\n').collect();
    if a.len() != b.len() {
        return Err(format!("the edit changed the line count from {} to {}", b.len(), a.len()));
    }
    let ending = |line: &str| -> &'static str {
        if line.ends_with("\r\n") {
            "\r\n"
        } else if line.ends_with('\n') {
            "\n"
        } else {
            ""
        }
    };
    if ending(b[i]) != ending(a[i]) {
        return Err(format!("the edit changed the line ending of the %maxcore line (line {})", i + 1));
    }
    match b.iter().zip(&a).enumerate().find(|(k, (x, y))| *k != i && x != y) {
        Some((k, _)) => Err(format!("the edit changed line {}, which is not the %maxcore line", k + 1)),
        None => Ok(()),
    }
}

/// How the `retarget` reason names a target: "this machine"; a profile's name (clipped to
/// [`NAME_MAX_BYTES`]) with its id in parentheses; a deleted profile's id alone. The id matters
/// because `requested_target` is an id.
pub fn target_words_conn(conn: &Connection, target: &Target) -> Result<String, AppError> {
    match target {
        Target::Local => Ok("this machine".into()),
        Target::Server { profile_id } => {
            let id = clip(profile_id, ID_MAX_BYTES).0;
            match get_profile_conn(conn, profile_id) {
                Ok(profile) => Ok(format!("{} ({id})", clip(&profile.name, NAME_MAX_BYTES).0)),
                Err(AppError::NotFound(_)) => Ok(id),
                Err(e) => Err(e),
            }
        }
    }
}

/// The bytes `text` takes inside a serialised JSON string: the measure [`clip`] and
/// `audit::bounded_reasons` cut by.
fn serialised_len(text: &str) -> usize {
    serde_json::to_string(text).map_or(usize::MAX, |s| s.len().saturating_sub(2))
}

/// The `retarget` reason's message (M4d item 4): "%maxcore <a> → <b>: Anton moved it from <from> to
/// <to>", then "; was P4: <old P4 messages joined by "; ">" when P4 rows were removed. Only that suffix
/// is clipped, so the whole message fits [`REASON_MESSAGE_MAX_BYTES`] and the `%maxcore` values are
/// never lost. `from`/`to` are [`target_words_conn`]'s, already bounded.
pub fn retarget_message(maxcore_before: u64, maxcore_after: u64, from: &str, to: &str, old_p4: &[&str]) -> String {
    let head = format!("%maxcore {maxcore_before} → {maxcore_after}: Anton moved it from {from} to {to}");
    if old_p4.is_empty() {
        return head;
    }
    let suffix = format!("; was P4: {}", old_p4.join("; "));
    let budget = REASON_MESSAGE_MAX_BYTES.saturating_sub(serialised_len(&head));
    head + &clip(&suffix, budget).0
}

/// What a retarget records in the reasons, besides the rows it keeps.
#[derive(Debug, Clone, Copy)]
pub struct RetargetRecord<'a> {
    pub maxcore_before: u64,
    pub maxcore_after: u64,
    pub from_words: &'a str,
    pub to_words: &'a str,
    pub verdict: MemoryVerdict,
}

/// The job's reasons after a retarget (M4d item 4), pure: every `P4` row removed and its message
/// carried into the appended `retarget` row; a new `P4` appended when `verdict` is `Warns` or
/// `Unknown`; every other row kept, in order. Returns (all the reasons, the appended ones — the audit
/// row's).
pub fn retarget_reasons(stored: &[McpReason], record: &RetargetRecord<'_>) -> (Vec<McpReason>, Vec<McpReason>) {
    let old_p4: Vec<&str> = stored.iter().filter(|r| r.row == "P4").map(|r| r.message.as_str()).collect();
    let mut appended = vec![McpReason {
        row: RETARGET_ROW.into(),
        message: retarget_message(record.maxcore_before, record.maxcore_after, record.from_words, record.to_words, &old_p4),
    }];
    if record.verdict != MemoryVerdict::Fits {
        appended.push(McpReason::proposed(&ProposedReason::Memory(record.verdict)));
    }
    let all = stored.iter().filter(|r| r.row != "P4").cloned().chain(appended.iter().cloned()).collect();
    (all, appended)
}

/// Phase 1 (M4d item 3): one short read under the lock, then the preflight and the edit with **no
/// lock held**. `target` is `submit_job`'s spelling (`None` = this machine, else a profile id).
/// `edit` sets the input's `%maxcore` (`apply_maxcore` in the app); its output must pass
/// [`check_maxcore_edit`], else `Internal` and nothing is written.
pub fn plan_retarget_with(
    world: &dyn RetargetWorld,
    job_id: &str,
    target: Option<&str>,
    edit: impl Fn(&str, u64) -> Result<String, String>,
) -> Result<RetargetPlan, AppError> {
    let to = requested_target(target);
    let (from, input_before) = {
        let conn = world.db().lock()?;
        let job = get_job_conn(&conn, job_id)?;
        let from = target_of(retargetable(&job)?.to_string());
        if from == to {
            return Err(AppError::Invalid(format!("job {job_id} is already set to run on {}", target_text(&to))));
        }
        check_run_target_conn(&conn, &to)?;
        (from, job.input_content)
    };
    let maxcore_before = match read_maxcore(&input_before) {
        Ok(Some(v)) => v,
        Ok(None) => {
            return Err(AppError::Conflict(format!("job {job_id} cannot be retargeted: its input sets no %maxcore")));
        }
        Err(why) => return Err(AppError::Conflict(format!("job {job_id} cannot be retargeted: {why}"))),
    };
    let fitted = world.maxcore(&to)?;
    let input_after = edit(&input_before, fitted.mib).map_err(|e| AppError::Internal(format!("retarget of job {job_id}: {e}")))?;
    check_maxcore_edit(&input_before, &input_after, fitted.mib)
        .map_err(|why| AppError::Internal(format!("retarget of job {job_id}: post-condition: {why}; nothing was written")))?;
    let verdict = world.verdict(&input_after, &to)?;
    Ok(RetargetPlan {
        job_id: job_id.to_string(),
        from,
        to,
        input_before,
        input_after,
        maxcore_before,
        maxcore_after: fitted.mib,
        verdict,
    })
}

/// Phase 2 (M4d items 3–5): one `BEGIN IMMEDIATE` transaction on the caller's locked connection.
/// The row is re-read and must still be retargetable with the `mcp_target` and `input_content` phase
/// 1 read; the new target must still be a run target. Then the input, the target and the reasons
/// are written (a compare-and-swap on both read columns), the `app:retarget` audit row appended, the
/// row re-read as the post-condition, and the transaction committed. Any `Err` leaves nothing written.
pub fn commit_retarget_conn(conn: &Connection, plan: &RetargetPlan) -> Result<Retargeted, AppError> {
    let tx = begin_immediate(conn)?;
    let job = get_job_conn(&tx, &plan.job_id)?;
    let stored = retargetable(&job)?;
    if stored != target_text(&plan.from) || job.input_content != plan.input_before {
        return Err(AppError::Conflict(format!("job {}: {CHANGED_WHILE_RETARGETING}", plan.job_id)));
    }
    check_run_target_conn(&tx, &plan.to)?;

    let from_words = target_words_conn(&tx, &plan.from)?;
    let to_words = target_words_conn(&tx, &plan.to)?;
    let record = RetargetRecord {
        maxcore_before: plan.maxcore_before,
        maxcore_after: plan.maxcore_after,
        from_words: &from_words,
        to_words: &to_words,
        verdict: plan.verdict,
    };
    let (all, appended) = retarget_reasons(&stored_reasons(&job.id, job.mcp_reasons.as_deref())?, &record);
    let (from, to) = (target_text(&plan.from), target_text(&plan.to));

    let n = tx.execute(
        "UPDATE jobs SET input_content = ?1, mcp_target = ?2, mcp_reasons = ?3 \
         WHERE id = ?4 AND status = 'draft' AND origin = 'mcp' AND mcp_state IS NULL AND auto_retry = 0 \
           AND mcp_target = ?5 AND input_content = ?6",
        params![plan.input_after, to, reasons_json(&job.id, &all)?, job.id, from, plan.input_before],
    )?;
    if n != 1 {
        return Err(AppError::Conflict(format!("job {}: {CHANGED_WHILE_RETARGETING}", plan.job_id)));
    }
    let args = serde_json::json!({ "job_id": job.id, "from": from, "to": to }).to_string();
    append_audit_conn(
        &tx,
        &AuditEntry {
            tool: RETARGET_TOOL,
            args: &args,
            disposition: None,
            reasons: &appended,
            job_id: Some(&job.id),
            grant_id: job.grant_id.as_deref(),
        },
    )?;

    // Post-condition (rule #9), in our terms: the row now holds the edited input and the new target.
    let updated = get_job_conn(&tx, &job.id)?;
    if updated.input_content != plan.input_after || updated.mcp_target.as_deref() != Some(to) {
        return Err(AppError::Internal(format!("retarget of job {}: the row does not read back as written; rolled back", job.id)));
    }
    tx.commit()?;
    Ok(Retargeted {
        job: updated,
        from: from.to_string(),
        to: to.to_string(),
        maxcore_before: plan.maxcore_before,
        maxcore_after: plan.maxcore_after,
        verdict: plan.verdict,
    })
}

/// The whole retarget with an injected edit: phase 1, then phase 2 under the database lock.
pub fn retarget_with(
    world: &dyn RetargetWorld,
    job_id: &str,
    target: Option<&str>,
    edit: impl Fn(&str, u64) -> Result<String, String>,
) -> Result<Retargeted, AppError> {
    let plan = plan_retarget_with(world, job_id, target, edit)?;
    let conn = world.db().lock()?;
    commit_retarget_conn(&conn, &plan)
}

/// The app's retarget: [`retarget_with`] over `apply_maxcore` (the builder's own edit).
pub fn retarget_mcp_draft_core(world: &dyn RetargetWorld, job_id: &str, target: Option<&str>) -> Result<Retargeted, AppError> {
    retarget_with(world, job_id, target, crate::memory::apply_maxcore)
}

/// [`retarget_mcp_draft_core`], then `job:status` for the job through `sink` with its current
/// (unchanged) status — the command's body, `AppHandle`-free.
///
/// The event is **after the commit and outside the lock**: the core has returned, so phase 2's guard
/// on `DbState` is dropped and the row is written, and a view that re-reads on the event sees the
/// new `mcp_target`, input and reasons. A retarget changes none of `status`, so no other event
/// would tell an open Jobs list or job detail to re-read the row (the `cancel_requested_at` writes
/// emit for the same reason, `commands::jobs`). A refused retarget wrote nothing and emits nothing.
pub fn retarget_and_announce(
    world: &dyn RetargetWorld,
    sink: &dyn PollerSink,
    job_id: &str,
    target: Option<&str>,
) -> Result<Retargeted, AppError> {
    let done = retarget_mcp_draft_core(world, job_id, target)?;
    sink.status(job_id, done.job.status);
    Ok(done)
}
