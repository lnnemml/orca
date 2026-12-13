//! **One automatic retry of a job lost to a server restart** (ADR-024 o29, unit A8; supersedes
//! o25.1's "no automatic restart" for that one case).
//!
//! A remote job whose `.started` names a boot that is no longer the server's — `Evidence::Lost {
//! stale_boot: true }`: the server restarted since the job started — is retried **once**, as a **new
//! job** (new id, new job dir, rule #3) with the **same upload set**, on the same run target. The lost
//! row stays `lost`, with its evidence. Every other `lost` job is the user's to start again.
//!
//! - **The decision is pure** ([`should_retry`]) over a snapshot ([`Facts`]) read inside the Lost
//!   write's own transaction ([`decide_in_tx`]), so no poller step ever has to revisit a terminal row
//!   (the candidates list only live statuses). Every refusal is a [`NoRetry`] with its stored text.
//! - **The retry row** ([`create_retry_conn`]) is inserted as a `draft` through the app's one job
//!   insert (`create_job_with_source_conn`: the index map minted, the lineage stamp in the INSERT),
//!   then the rest of the copy list in one UPDATE of the same transaction (the re-opt pattern), with
//!   `retry_of_job_id` and `auto_retry = 1`. **Post-condition (rule #9):** the retry's
//!   `input_content` and `aux_files_json` hash equal to the lost row's — a check of what the copy
//!   wrote, read back from the database.
//! - **Crash windows.** The decision, the draft and its audit pre-row commit with the Lost write or
//!   not at all: a crash before the commit leaves the job live (the next step decides again); a crash
//!   after it leaves a visible `draft` retry, which the user may run.
//! - **The submit** ([`super::Poller::submit_retry`]) runs after the commit, after the drain and the
//!   lost job's `job:status`, on the step's thread, under the retry's own in-flight guard: the first
//!   submit path (`submit_remote_expecting`: `persist_submit` with the upload-set check, then the ssh
//!   steps), every server gate unchanged. Its outcome is the audit outcome row.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use super::evidence::Evidence;
use super::Poller;
use crate::commands::jobs::{create_job_with_source_conn, get_job_conn};
use crate::commands::remote_jobs::{announcing_change, attempt_with_contact};
use crate::commands::server_profiles::get_profile_conn;
use crate::error::AppError;
use crate::lineage::SourceStamp;
use crate::local_backend::{job_dir_files, read_aux_files};
use crate::mcp::audit::{append_audit_conn, AuditEntry};
use crate::mcp::steps::McpReason;
use crate::models::job::{Job, JobOrigin, JobStatus};
use crate::models::server_profile::ServerProfile;
use crate::ssh_backend::{align_remote_pal, run_target, sha256_of, submit_remote_expecting};

/// The `tool` of both audit rows of an automatic retry (o29 item 6). `app:` marks a row the app wrote
/// on its own, never an MCP call; experiment metrics filter `tool NOT LIKE 'app:%'`.
pub const AUTO_RETRY_TOOL: &str = "app:auto_retry";

/// Why a lost job is not retried automatically (o29 item 2), each with the text the lost row stores
/// after "Not retried automatically: ".
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoRetry {
    /// `stale_boot: false`: the wrapper died in the same boot (an OOM or outside kill of the wrapper).
    NoRestart,
    /// The lost job is itself an automatic retry (F3: never a retry of a retry).
    IsRetry,
    /// A retry of it exists already (F3: at most one per original).
    AlreadyRetried,
    /// A cancel was recorded — folded into the Lost write as `DROPPED_CANCEL_NOTE`.
    Cancelled,
    /// `backend_id` is NULL (the profile was deleted).
    ProfileGone,
    /// The profile's `auto_retry_lost` is off.
    SwitchedOff { profile: String },
    /// `run_target` refuses the profile (unverified, no mask, slot count) — the check `persist_submit`
    /// makes.
    NotRunTarget(String),
    /// The lost job has no local dir, or a file of its upload set is missing or unreadable there.
    FilesMissing(String),
    /// Fork A: the upload derived now (the copied input, `%pal` aligned to the profile's current mask)
    /// is not the one in the lost job's local dir.
    ProfileChanged,
    /// The upload cannot be derived again at all (an input `%pal` that does not read, an aux name
    /// outside the job dir). The submit would refuse the same way.
    NotDerivable(String),
    /// Fork C: an `origin='mcp'` job whose grant is revoked.
    GrantRevoked,
    /// The retry row could not be written, or its copy failed the post-condition; nothing of it was
    /// kept (the savepoint was rolled back).
    NotCreated(String),
}

impl NoRetry {
    /// The stored reason.
    pub(crate) fn reason(&self) -> String {
        match self {
            NoRetry::NoRestart => "the server did not restart; the job's wrapper died in the same boot".into(),
            NoRetry::IsRetry => "it is itself an automatic retry".into(),
            NoRetry::AlreadyRetried => "it was already retried once".into(),
            NoRetry::Cancelled => "you cancelled it".into(),
            NoRetry::ProfileGone => "its server profile is gone".into(),
            NoRetry::SwitchedOff { profile } => format!("automatic retry is off for server profile {profile}"),
            NoRetry::NotRunTarget(why) => why.clone(),
            NoRetry::FilesMissing(why) => format!("the job's files are not on this computer ({why})"),
            NoRetry::ProfileChanged => "the server profile changed since the job was submitted".into(),
            NoRetry::NotDerivable(why) => format!("its upload cannot be prepared again ({why})"),
            NoRetry::GrantRevoked => "Claude's grant was revoked".into(),
            NoRetry::NotCreated(why) => format!("the retry could not be created ({why})"),
        }
    }
}

/// What [`should_retry`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Retry, carrying exactly this upload set: `(name, sha256)`, sorted by name — the same-named files
    /// of the lost job's local dir, which the current derivation reproduces.
    Retry { expected: Vec<(String, String)> },
    NoRetry(NoRetry),
}

/// The grant of an `origin='mcp'` job, as Fork C reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GrantFact {
    /// No grant: a user job, or a PROPOSED draft Anton ran himself (`grant_id` NULL).
    None,
    /// A grant that is not revoked — active or expired (an expiry does not stop the retry).
    NotRevoked,
    Revoked,
}

/// The lost job's local files, by name: their sha256, or why one could not be read. `Err`: the job has
/// no local dir.
pub(crate) type LocalFiles = Result<BTreeMap<String, Result<String, String>>, String>;

/// The snapshot the decision reads — everything from the Lost write's transaction and the lost job's
/// local dir, so [`should_retry`] itself reads nothing.
pub(crate) struct Facts<'a> {
    pub(crate) stale_boot: bool,
    /// The lost row's `auto_retry`.
    pub(crate) auto_retry: bool,
    /// A row with `retry_of_job_id` = the lost job exists.
    pub(crate) retry_exists: bool,
    /// `cancel_requested_at` was set when the transaction read the row.
    pub(crate) cancel_requested: bool,
    /// The profile `backend_id` names; `None` when it is NULL (or the row is gone).
    pub(crate) profile: Option<&'a ServerProfile>,
    pub(crate) grant: GrantFact,
    pub(crate) input_content: &'a str,
    pub(crate) aux: &'a [(String, String)],
    pub(crate) local: &'a LocalFiles,
}

/// **The decision** (o29 item 2), pure. The first refusal that applies wins, in o29's order — except
/// that the files are checked before Fork A's comparison, which needs them.
pub(crate) fn should_retry(f: &Facts<'_>) -> Decision {
    use NoRetry::*;
    let no = Decision::NoRetry;
    if !f.stale_boot {
        return no(NoRestart);
    }
    if f.auto_retry {
        return no(IsRetry);
    }
    if f.retry_exists {
        return no(AlreadyRetried);
    }
    if f.cancel_requested {
        return no(Cancelled);
    }
    let Some(profile) = f.profile else { return no(ProfileGone) };
    if !profile.auto_retry_lost {
        return no(SwitchedOff { profile: profile.name.clone() });
    }
    let mask = match run_target(profile) {
        Ok(mask) => mask,
        // The refusal's own words, without the error kind's "backend error: " prefix.
        Err(AppError::Backend(why) | AppError::Invalid(why)) => return no(NotRunTarget(why)),
        Err(e) => return no(NotRunTarget(e.to_string())),
    };
    let derived = match derived_upload(f.input_content, f.aux, mask) {
        Ok(derived) => derived,
        Err(why) => return no(NotDerivable(why)),
    };
    let local = match f.local {
        Ok(local) => local,
        Err(why) => return no(FilesMissing(why.clone())),
    };
    // By name only: the lost job's dir also holds output.out, markers and .tsp-out/, ignored here.
    for name in derived.keys() {
        match local.get(name) {
            None => return no(FilesMissing(format!("{name}: not read"))),
            Some(Err(why)) => return no(FilesMissing(format!("{name}: {why}"))),
            Some(Ok(_)) => {}
        }
    }
    if derived.iter().any(|(name, sha)| local.get(name) != Some(&Ok(sha.clone()))) {
        return no(ProfileChanged);
    }
    if f.grant == GrantFact::Revoked {
        return no(GrantRevoked);
    }
    Decision::Retry { expected: derived.into_iter().collect() }
}

/// The upload a submit to `mask` would carry for this input and these aux files — as `write_local_dir`
/// derives it (`align_remote_pal`, `job_dir_files`) — as `name → sha256`.
fn derived_upload(input: &str, aux: &[(String, String)], mask: &str) -> Result<BTreeMap<String, String>, String> {
    let (aligned, _) = align_remote_pal(input, mask)?;
    let files = job_dir_files(&aligned, aux).map_err(|e| e.to_string())?;
    Ok(files.into_iter().map(|(name, bytes)| (name.to_string(), sha256_of(bytes))).collect())
}

/// The sha256 of each named file in `dir` (by name only), or why it could not be read.
fn local_files(dir: Option<&str>, names: impl Iterator<Item = String>) -> LocalFiles {
    let dir = dir.ok_or_else(|| "the job has no local job dir".to_string())?;
    Ok(names
        .map(|name| {
            let read = std::fs::read(Path::new(dir).join(&name)).map(|bytes| sha256_of(&bytes)).map_err(|e| e.to_string());
            (name, read)
        })
        .collect())
}

/// A retry decided and created in the Lost transaction, for the submit after the commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedRetry {
    pub(crate) lost_id: String,
    pub(crate) retry_id: String,
    pub(crate) profile_id: String,
    pub(crate) expected: Vec<(String, String)>,
}

/// The decision line the lost row's `error_message` gains (o29 item 3) — **one line**: the job
/// detail reads it as the message's last line, so a line break inside it (a title may hold one — MCP
/// `create_job`, `rename_job` — or a reason quoting an error) would make the card show another line, or
/// a forged "Not retried automatically: …" for a job that was retried. Every line-break character is
/// replaced by a space ([`one_line`]); the retry row's own title stays the copy it is.
pub(crate) fn decision_line(retry_title: Option<&str>, no: Option<&NoRetry>) -> String {
    let line = match (retry_title, no) {
        (Some(title), _) => format!("Retried automatically as {title} (the server restarted since the job started)."),
        (None, Some(no)) => format!("Not retried automatically: {}.", no.reason()),
        (None, None) => "Not retried automatically.".into(),
    };
    one_line(&line)
}

/// `text` with every line-break character (LF, CR, VT, FF, NEL, LS, PS) replaced by a space.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if matches!(c, '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{85}' | '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .collect()
}

/// **The decision inside the Lost transaction** (o29 item 3), after the `live_row` check and the Lost
/// write: `lost` is the row as this transaction read it before the write, `cancel_requested` its
/// `cancel_requested_at`. Reads the facts, decides, and on Retry creates the draft and its audit
/// pre-row under a savepoint (a failed copy is rolled back alone and becomes the reason, so the Lost
/// write still commits); then appends the decision line to the lost row. The caller commits.
pub(super) fn decide_in_tx(conn: &Connection, lost: &Job, evidence: &Evidence, cancel_requested: bool) -> Result<Option<PlannedRetry>, AppError> {
    let stale_boot = matches!(evidence, Evidence::Lost { stale_boot: true, .. });
    let retry_exists = conn
        .query_row("SELECT 1 FROM jobs WHERE retry_of_job_id = ?1", params![lost.id], |_| Ok(()))
        .optional()?
        .is_some();
    let profile = match &lost.backend_id {
        None => None,
        Some(id) => match get_profile_conn(conn, id) {
            Ok(p) => Some(p),
            Err(AppError::NotFound(_)) => None,
            Err(e) => return Err(e),
        },
    };
    let grant = match (&lost.origin, &lost.grant_id) {
        (JobOrigin::Mcp, Some(grant_id)) => {
            let revoked: Option<String> =
                conn.query_row("SELECT revoked_at FROM mcp_grants WHERE id = ?1", params![grant_id], |r| r.get(0))?;
            if revoked.is_some() { GrantFact::Revoked } else { GrantFact::NotRevoked }
        }
        _ => GrantFact::None,
    };
    let aux = read_aux_files(conn, &lost.id)?;
    let names = std::iter::once("input.inp".to_string()).chain(aux.iter().map(|(name, _)| name.clone()));
    let local = local_files(lost.job_dir.as_deref(), names);
    let facts = Facts {
        stale_boot,
        auto_retry: lost.auto_retry,
        retry_exists,
        cancel_requested,
        profile: profile.as_ref(),
        grant,
        input_content: &lost.input_content,
        aux: &aux,
        local: &local,
    };

    let (line, planned) = match should_retry(&facts) {
        Decision::NoRetry(no) => (decision_line(None, Some(&no)), None),
        Decision::Retry { expected } => {
            let profile_id = profile.as_ref().map(|p| p.id.clone()).unwrap_or_default();
            conn.execute_batch("SAVEPOINT auto_retry")?;
            match create_retry_conn(conn, lost).and_then(|retry| {
                pre_row_conn(conn, &lost.id, &retry.id, &profile_id)?;
                Ok(retry)
            }) {
                Ok(retry) => {
                    conn.execute_batch("RELEASE auto_retry")?;
                    let planned = PlannedRetry { lost_id: lost.id.clone(), retry_id: retry.id.clone(), profile_id, expected };
                    (decision_line(Some(&retry.title), None), Some(planned))
                }
                Err(e) => {
                    conn.execute_batch("ROLLBACK TO auto_retry; RELEASE auto_retry")?;
                    (decision_line(None, Some(&NoRetry::NotCreated(e.to_string()))), None)
                }
            }
        }
    };
    let noted = conn.execute(
        "UPDATE jobs SET error_message = CASE WHEN error_message IS NULL OR error_message = '' THEN ?1 \
         ELSE error_message || char(10) || ?1 END WHERE id = ?2",
        params![line, lost.id],
    )?;
    // The row was read live in this transaction: a line that lands nowhere is a bug, and the caller's
    // transaction is dropped rather than committed without it.
    if noted != 1 {
        return Err(AppError::Internal(format!("job {}: the retry decision line matched {noted} rows", lost.id)));
    }
    Ok(planned)
}

/// The lineage stamp the lost row holds, as the job insert takes it.
fn stamp_of(job: &Job) -> SourceStamp {
    match (&job.source_ref, &job.source_note) {
        (Some(source_ref), _) => SourceStamp::Recorded { source_ref: source_ref.clone(), source_job_id: job.source_job_id.clone() },
        (None, Some(note)) => SourceStamp::Unrecorded { note: note.clone() },
        (None, None) => SourceStamp::None,
    }
}

/// **The retry row** (o29 item 5): a `draft` through the app's one job insert — the title with
/// " (retry)", the input, the scene and its log, the lineage stamp (`SourceStamp::columns` accepts a
/// Recorded one whose source is gone) — then, in one UPDATE, the rest of the copy list read from the
/// lost row: `aux_files_json` (a NEB job's `product.xyz`), the run target, the group and pathway, the
/// ensemble linkage (Fork B), `origin` and `mcp_target`; and `retry_of_job_id`, `auto_retry = 1`.
/// `grant_id`, `mcp_state` and `mcp_reasons` stay NULL: the retry charges no grant. Then the
/// post-condition (rule #9): input and aux, read back, hash equal to the lost row's.
pub(crate) fn create_retry_conn(conn: &Connection, lost: &Job) -> Result<Job, AppError> {
    let title = format!("{} (retry)", lost.title);
    let retry = create_job_with_source_conn(
        conn,
        &title,
        &lost.input_content,
        lost.scene_json.as_deref(),
        lost.scene_log_json.as_deref(),
        &stamp_of(lost),
    )?;
    let copied = conn.execute(
        "UPDATE jobs SET (aux_files_json, backend_id, group_id, pathway_id, source_ensemble_job_id, \
                          source_conformer_index, origin, mcp_target, retry_of_job_id, auto_retry) = \
             (SELECT l.aux_files_json, l.backend_id, l.group_id, l.pathway_id, l.source_ensemble_job_id, \
                     l.source_conformer_index, l.origin, l.mcp_target, l.id, 1 FROM jobs l WHERE l.id = ?1) \
         WHERE id = ?2 AND status = 'draft'",
        params![lost.id, retry.id],
    )?;
    if copied != 1 {
        return Err(AppError::Internal(format!("the retry's copy matched {copied} rows")));
    }
    let upload = |id: &str| -> Result<(String, Option<String>), AppError> {
        Ok(conn.query_row("SELECT input_content, aux_files_json FROM jobs WHERE id = ?1", params![id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?)
    };
    let digest = |(input, aux): (String, Option<String>)| (sha256_of(input.as_bytes()), aux.map(|a| sha256_of(a.as_bytes())));
    let (want, got) = (digest(upload(&lost.id)?), digest(upload(&retry.id)?));
    if want.0 != got.0 {
        return Err(AppError::Internal("its copy of input_content differs from the lost job's".into()));
    }
    if want.1 != got.1 {
        return Err(AppError::Internal("its copy of aux_files_json differs from the lost job's".into()));
    }
    get_job_conn(conn, &retry.id)
}

/// The audit pre-row (o29 item 6), in the creation transaction: no grant, `disposition` NULL.
fn pre_row_conn(conn: &Connection, lost_id: &str, retry_id: &str, profile_id: &str) -> Result<(), AppError> {
    let reasons = [McpReason {
        row: "auto_retry".into(),
        message: format!("retry of {lost_id}: the server restarted since the job started"),
    }];
    let args = serde_json::json!({ "retry_of": lost_id, "profile_id": profile_id }).to_string();
    append_audit_conn(
        conn,
        &AuditEntry { tool: AUTO_RETRY_TOOL, args: &args, disposition: None, reasons: &reasons, job_id: Some(retry_id), grant_id: None },
    )
}

/// The audit outcome row (o29 item 6) in step C's encoding: the retry's status now (or `gone`) and the
/// attempt's description — its outcome, the memory notice and the `%pal` notice folded in.
fn outcome_row(poller: &Poller<'_>, planned: &PlannedRetry, message: &str) -> Result<(), AppError> {
    let conn = poller.db.lock()?;
    let state = match get_job_conn(&conn, &planned.retry_id) {
        Ok(job) => job.status.as_str().to_string(),
        Err(AppError::NotFound(_)) => "gone".to_string(),
        Err(e) => return Err(e),
    };
    let reasons = [McpReason::state(&state), McpReason::step_b(message)];
    let args = serde_json::json!({ "retry_of": planned.lost_id, "profile_id": planned.profile_id }).to_string();
    append_audit_conn(
        &conn,
        &AuditEntry {
            tool: AUTO_RETRY_TOOL,
            args: &args,
            disposition: None,
            reasons: &reasons,
            job_id: Some(&planned.retry_id),
            grant_id: None,
        },
    )
}

/// What [`Poller::submit_retry`] did, for the tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Submitted {
    /// The attempt ran; its description (the outcome row's `step_b` message).
    Attempted(String),
    /// Another operation held the retry's guard: nothing was attempted; the retry stays a `draft`.
    Busy,
}

impl Poller<'_> {
    /// **The retry's submit** (o29 item 4), after the Lost commit, the drain and the lost job's
    /// `job:status`: first the new draft's own `job:status` (`draft`), then the retry's in-flight guard — held from before `persist_submit` until the attempt
    /// ends, so the next tick cannot label the fresh job "not on the server" mid-upload and a Retry or
    /// Cancel cannot race it — then `announcing_change` around `attempt_with_contact` around
    /// `submit_remote_expecting`, as MCP step B submits; then the outcome row. Nothing here fails the
    /// lost job's step: a failure is the outcome row's text, or a log line when even that cannot be
    /// written.
    pub(crate) fn submit_retry(&self, planned: &PlannedRetry) -> Submitted {
        // The new draft reaches the job list now, whatever its submit does (the list re-reads on any
        // `job:status`): a refused or interrupted submit leaves a visible draft without a reload.
        self.sink.status(&planned.retry_id, JobStatus::Draft);
        let Some(guard) = self.in_flight.try_acquire(&planned.retry_id) else {
            let message = "not submitted: another operation holds the retry; it stays a draft";
            self.write_outcome_row(planned, message);
            return Submitted::Busy;
        };
        let attempt = announcing_change(self.db, self.sink, &planned.retry_id, |job| {
            attempt_with_contact(self.remote, self.memory, self.sink, &job.id, self.runner, |runner| {
                submit_remote_expecting(self.db, runner, self.sink, self.data_dir, &job.id, &planned.profile_id, &planned.expected)
            })
        });
        let message = match &attempt {
            Ok(a) => crate::mcp::step_b::describe(a, &planned.profile_id),
            Err(e) => e.to_string(),
        };
        self.write_outcome_row(planned, &message);
        drop(guard);
        Submitted::Attempted(message)
    }

    fn write_outcome_row(&self, planned: &PlannedRetry, message: &str) {
        if let Err(e) = outcome_row(self, planned, message) {
            eprintln!(
                "[OrcaStudio] remote poller: the automatic retry {} of job {}: its audit outcome row could not be written: {e}",
                planned.retry_id, planned.lost_id
            );
        }
    }
}

#[cfg(test)]
mod tests;
