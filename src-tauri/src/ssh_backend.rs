//! The remote backend's core (ADR-024 o, unit 5.3 B1): submit a job to a server profile, retry
//! it, label it. **Tauri-free**: every function takes the database as `&DbState`,
//! locked only around its own reads and writes — **never across an ssh call** (a submit can take a
//! minute) — and a [`CommandRunner`]: the real `SystemRunner` in the app, a fake or a local loop in
//! the tests. `execution_backend::SshBackend` is the thin `AppHandle` wrapper over it.
//!
//! **A job is remote iff its coordinates are non-NULL** ([`coordinates`], ADR-024 o item 1): the
//! profile host it was submitted to, its job dir `<root>/jobs/<id>` and its slot socket, written
//! once, before any ssh, and never rewritten from the profile. Every later call uses them, never
//! the profile's current values (n 6b). `backend_id` only names the profile.
//!
//! **The submit sequence** ([`submit_remote`]) — what each step leaves behind if it fails:
//!
//! | step | what | the row after a failure here |
//! |---|---|---|
//! | 1 | checks, no ssh: a draft without coordinates; the profile a run target (n item 2); the input's `%pal` aligned **downward** to the mask ([`align_remote_pal`], o 14.2) and written with the aux files into the local job dir, which is listed — an unreadable `%pal`, over 1000 files or a name outside the path rule refuses | **row unchanged** (`draft`, no coordinates); the local dir may be written, and is rewritten on the next attempt (o 14.4) |
//! | 2 | **persist** (o 3.1): one transaction sets `queued`, `backend_id`, the coordinates and the local `job_dir` | the transaction rolls back: `draft` |
//! | 3 | **prepare** (o 3.2, 13.1): read-only; every existing component of the root a directory at its own realpath, `<root>/bin` included | `queued` + coordinates; label: "not on the server" |
//! | 4 | **install** when `bin/`, `tsp/` or any uploaded script (wrapper, cancel, collect) is missing, then **prepare again**: every script must now hash right (post-condition, rule #9) | same |
//! | 5 | **upload**: `rsync -a --checksum --mkpath`, never `--delete` | same |
//! | 6 | **the submit call** (o 3.3): `Enqueued`, a typed refusal (`Refusal`, o23.7), `RefusedKup`, `FailedAfterClaim`, or no readable reply | `queued` + coordinates; the label call decides from the server — or, after a slot refusal, the poller's re-check (o23) |
//!
//! Steps 3–6 **never change the status**: the row stays `queued` with its coordinates whatever
//! happens, because only the server knows what happened (Decision c), and the label call (o 3.4)
//! resolves every such row. They write three things only, in one statement ([`record_attempt`]):
//! - `error_message` = the attempt's failure, for people (cleared on `Enqueued`);
//! - `submit_pending_since` (v22, ADR-024 o23.5): a submit the user started that the slot check
//!   refused (slot busy, slot check error) becomes **pending** — `COALESCE(…, now)`, so a later
//!   refusal keeps the first time — and the poller re-checks it every status period
//!   (`poller::pending`), submitting it once the slot frees; `Enqueued` clears it;
//! - the profile's stamp is cleared **only** for [`SubmitOutcome::KillUserProcesses`], i.e. only for
//!   `SubmitReply::RefusedKup` — never by reading a refusal's text (n item 7, o 13.3).
//!
//! Every write of the pending flag emits `job:status` once its lock is released (o22.14.5's rule;
//! `record_attempt` takes the sink for it).
//!
//! **Retry** ([`resubmit_remote`]) re-derives the local input with the profile's *current* mask
//! (step 1 without the persist), then steps 3–6 from the recorded coordinates — only for a job the
//! label call finds "not on the server" (o 3.4: "submit interrupted" is never retried), and never
//! for a pending one (o23.8: the poller re-checks it). The pending re-check derives its plan the
//! same way ([`pending_plan`]), minus the label call and the upload.
//! **The re-enqueue** (unit 5.4b, ADR-024 o25.4, o25.14): [`reenqueue_plan`] derives the input in
//! memory with the profile's current mask and binds the call to the local dir's digests — a
//! difference is "the profile changed", decided locally, no call, nothing written; an unverified
//! profile is a wait. The call itself is [`submit_call`] over the re-enqueue form of the values.
//! [`sweep_call`] runs `cancel.sh sweep` for a `Lost` job's orphans (o25.2), and
//! [`collect_readying`] is the ordinary step's collect, which readies the server once when the
//! collector is not installed (o25.7).
//! **The poller's calls** (unit 5.3 B2): [`poll_log_remote`] reads one chunk of the remote
//! `output.out` (o item 7), and [`fetch_remote`] downloads a finished job's files and checks them
//! against the server's own listing (o item 6). Both are read-only on the server and write nothing to
//! the database; what they mean for the row is the poller's (`crate::poller`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::params;
use serde::Serialize;

use crate::commands::jobs::get_job_conn;
use crate::commands::server_profiles::{clear_verified, get_profile_conn, live_remote_jobs};
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::mcp::steps::refuse_target_mismatch_conn;
use crate::local_backend::{align_pal_nprocs, job_dir_files, prepare_job_dir_with, read_aux_files, read_pal_nprocs};
use crate::memory::{estimate, submit_memory_notice, RankRule, SubmitHostFacts};
use crate::models::job::{Job, JobStatus};
use crate::models::server_profile::{distinct_cpus, is_run_target, parse_core_mask, validate_host, ServerProfile};
use crate::remote::classify::{classify, Classification, Outcome};
use crate::remote::prepare::{
    check_prepare, parse_install_reply, parse_prepare_reply, InstallArgs, PrepareArgs, Prepared,
};
use crate::remote::run::{parse_mkjob_reply, parse_run_reply, JobScript, MkjobArgs, RunArgs, RunReply};
use crate::execution_backend::{FetchPolicy, LogChunk};
use crate::poller::PollerSink;
use crate::remote::poll::{parse_poll_reply, PollLogArgs};
use crate::remote::scripts::{stdin_with_values, INSTALL, LABEL, LIST, MKJOB, POLL_LOG, PREPARE, RUN, SUBMIT};
use crate::remote::slot_socket_path;
use crate::remote::snapshot::{Attempt, JobIdentity};
use crate::remote::ssh::{ssh_bash_argv, CommandRunner, ProcessOutput, SSH_PROGRAM};
use crate::remote::submit::{
    label, parse_label_reply, parse_submit_reply, remote_job_dir, KupEvidence, Label, LabelArgs,
    LabelFacts, Refusal, SubmitArgs, SubmitReply,
};
use crate::remote::sync::{
    compare_download, download_argv, download_selects, list_dir, parse_list_reply, upload_argv, upload_expected, Digest,
    ListArgs, RSYNC_PROGRAM,
};
use crate::remote::wire::parse_snapshot;

/// The bound on each small call (prepare, install, label, mkjob), connect included. Derived from the
/// scripts' own bounds with margin: ssh's 10 s connect plus, at worst, the install's six
/// `sha256sum`s at `timeout -k 1 5` (36 s) = 46 s; prepare's three `sha256sum`s (18 s) and its two
/// host-fact reads at `timeout -k 1 3` (8 s, o26.6) = 36 s; label's `tsp -l` 4 s.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// The bound on the submit call (o item 3.3.1): above the server's 20 s lock wait plus the 37 s
/// its bounded children can take at worst.
pub const SUBMIT_TIMEOUT: Duration = Duration::from_secs(60);

/// The upload's fixed allowance; the timeout grows with the bytes (o item 6).
const UPLOAD_BASE: Duration = Duration::from_secs(60);

/// The slowest upload rate the timeout allows for, in bytes per second. **Not measured** — a floor
/// chosen so a slow link is not killed mid-transfer; a killed upload only means a retry.
const UPLOAD_MIN_RATE: u64 = 256 * 1024;

/// The upload's timeout for `bytes` of input: [`UPLOAD_BASE`] plus `bytes` at [`UPLOAD_MIN_RATE`].
pub fn upload_timeout(bytes: u64) -> Duration {
    UPLOAD_BASE + Duration::from_secs(bytes / UPLOAD_MIN_RATE)
}

// --- Coordinates and refusals ---------------------------------------------------------------

/// Where a remote job lives (schema v20, ADR-024 o item 1). Recorded at submit, never rewritten.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteCoordinates {
    /// The profile's `~/.ssh/config` alias at submit time.
    pub host: String,
    /// `<root>/jobs/<job id>` on the server.
    pub job_dir: String,
    /// The slot's `tsp` socket, `<root>/tsp/slot<N>.sock`.
    pub socket: String,
}

/// A job's coordinates: `None` for a local job, all three for a remote one. A partial set is an
/// error, never "local" (the v20 CHECK forbids it; this is the Rust side of the same rule).
pub fn coordinates(job: &Job) -> Result<Option<RemoteCoordinates>, AppError> {
    match (&job.remote_host, &job.remote_job_dir, &job.remote_socket) {
        (None, None, None) => Ok(None),
        (Some(host), Some(job_dir), Some(socket)) => Ok(Some(RemoteCoordinates {
            host: host.clone(),
            job_dir: job_dir.clone(),
            socket: socket.clone(),
        })),
        _ => Err(AppError::Internal(format!("job {}: partial remote coordinates", job.id))),
    }
}

/// The root a remote job was submitted under, read from its recorded job dir `<root>/jobs/<id>` —
/// never the profile's current root (n 6b).
pub fn recorded_root(coords: &RemoteCoordinates, job_id: &str) -> Result<String, AppError> {
    let bad = || AppError::Internal(format!("job {job_id}: recorded job dir {:?} is not <root>/jobs/<id>", coords.job_dir));
    let root = coords.job_dir.strip_suffix(&format!("/jobs/{job_id}")).ok_or_else(bad)?;
    match remote_job_dir(root, job_id) {
        Ok(dir) if dir == coords.job_dir => Ok(root.to_string()),
        _ => Err(bad()),
    }
}

/// Remote-live (o22.5): a remote job in `queued`, `running` or `cancelling` — the server's to end.
/// The one Rust predicate behind [`refuse_if_remote_live`] and the cancel core's routing
/// (`commands::jobs::cancel_job_core`).
pub(crate) fn is_remote_live(job: &Job) -> bool {
    job.is_remote() && matches!(job.status, JobStatus::Queued | JobStatus::Running | JobStatus::Cancelling)
}

/// Refuse to act locally on a remote job that is not terminal (ADR-024 o item 2): a delete or a
/// local cancel here would set a local state the server contradicts — never a local `Cancelled`
/// for a job that may be on the server (Decision i). Remote-live = `queued`, `running` or
/// `cancelling` (o22.5). The exit is the remote cancel (`commands::jobs::cancel_job_core`, o22.3),
/// which routes such a job before any backend is reached; here this is the delete's refusal and
/// the local path's belt (`cancel_remote`, `local_backend::cancel`).
pub fn refuse_if_remote_live(job: &Job) -> Result<(), AppError> {
    if is_remote_live(job) {
        return Err(AppError::Backend(format!(
            "job {} is {} on server {}: cancel it first (the cancel goes through the server)",
            job.id,
            job.status.as_str(),
            job.remote_host.as_deref().unwrap_or_default()
        )));
    }
    Ok(())
}

/// A cancel of remote job `job` through the backend (the `SshBackend` arm of the cancel core's
/// guarded path): always refused. A live remote job never reaches it — the cancel core records and
/// delivers it (o22.3) — so this is the belt: a live job gets [`refuse_if_remote_live`]'s reason,
/// checked **first**, so it is never told there is "nothing to cancel"; a terminal one has nothing
/// to cancel.
pub fn cancel_remote(job: &Job) -> Result<(), AppError> {
    refuse_if_remote_live(job)?;
    Err(AppError::Backend(format!("job {} is '{}': there is nothing to cancel", job.id, job.status.as_str())))
}

// --- Calls ------------------------------------------------------------------------------------

/// The last 500 characters of a stream, trimmed, for a message.
pub(crate) fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    let skip = text.chars().count().saturating_sub(500);
    text.chars().skip(skip).collect()
}

fn exit_text(out: &ProcessOutput) -> String {
    out.code.map_or_else(|| "a signal".to_string(), |c| c.to_string())
}

/// Run one stdin-fed script on `host` (`ssh … -- <host> bash -s`, its values as a NUL list after
/// it, n item 11) and parse its reply. The reply is parsed first (an `error` record is the best
/// message); exit 255 is ssh's own failure (connect, auth, host key); a complete reply with any
/// exit status but 0 is not trusted (fail closed).
fn call<T, E: std::fmt::Display>(
    runner: &dyn CommandRunner,
    host: &str,
    what: &str,
    script: &str,
    values: &[String],
    timeout: Duration,
    parse: impl FnOnce(&[u8]) -> Result<T, E>,
) -> Result<T, String> {
    let argv = ssh_bash_argv(host).map_err(|e| format!("{what}: {e}"))?;
    let stdin = stdin_with_values(script, values).map_err(|e| format!("{what}: {e}"))?;
    let out = runner.run(SSH_PROGRAM, &argv, &stdin, timeout).map_err(|e| format!("{what}: {e}"))?;
    if out.code == Some(255) {
        return Err(format!("{what}: ssh failed (exit 255): {}", tail(&out.stderr)));
    }
    let parsed = parse(&out.stdout)
        .map_err(|e| format!("{what}: {e} (ssh exit {}; stderr: {:?})", exit_text(&out), tail(&out.stderr)))?;
    if out.code != Some(0) {
        return Err(format!("{what}: ssh exited with {} after a complete reply; not trusted", exit_text(&out)));
    }
    Ok(parsed)
}

/// The read-only prepare call and Rust's decision over its facts, with the host facts it read
/// (o26.6) — which the decision never looks at.
fn prepare_call(runner: &dyn CommandRunner, host: &str, sent: &PrepareArgs) -> Result<(Prepared, SubmitHostFacts), String> {
    let facts = call(runner, host, "prepare", PREPARE, &sent.values(), CALL_TIMEOUT, |out| {
        parse_prepare_reply(out, sent)
    })?;
    let prepared = check_prepare(&facts, sent).map_err(|refusal| format!("prepare: refused: {refusal}"))?;
    Ok((prepared, facts.host))
}

/// The install call: `bin/`, `tsp/` and the wrapper. Its answer is not the post-condition.
fn install_call(runner: &dyn CommandRunner, host: &str, root: &str) -> Result<(), String> {
    let sent = InstallArgs::new(root).map_err(|e| format!("install: {e}"))?;
    call(runner, host, "install", INSTALL, &sent.values(), CALL_TIMEOUT, |out| parse_install_reply(out, &sent))
        .map(|_| ())
}

/// The read-only label call for a remote job, by its recorded coordinates (o item 3.4).
pub(crate) fn label_call(runner: &dyn CommandRunner, coords: &RemoteCoordinates) -> Result<LabelReport, String> {
    let sent = LabelArgs::new(&coords.job_dir, &coords.socket).map_err(|e| format!("label: {e}"))?;
    let facts = call(runner, &coords.host, "label", LABEL, &sent.values(), CALL_TIMEOUT, |out| {
        parse_label_reply(out, &sent)
    })?;
    Ok(LabelReport { facts, label: label(&facts) })
}

// --- Submit -------------------------------------------------------------------------------------

/// The step of a submit that refused, before the server claimed anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmitStep {
    /// The read-only pre-upload call (o 3.2): a transport failure or a component's wrong shape.
    Prepare,
    /// `bin/`, `tsp/` or the wrapper could not be readied, or the prepare call after it did not
    /// find the wrapper hashing right (o 13.1).
    Install,
    /// The rsync upload (o 3.2).
    Upload,
    /// The submit call's own refusal (o 3.3, o23.7).
    Submit,
}

/// What one submit attempt did. The row is `queued` with its coordinates in every case; this says
/// what the user is offered next, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum SubmitOutcome {
    /// In the slot's `tsp` queue with this id; `.enqueued` is published.
    Enqueued { tsp_id: u64 },
    /// Nothing was claimed on the server: the job is "not on the server" (retry or cancel). A
    /// failed prepare, install or upload is `Refusal::Other` with its reason; the submit call's own
    /// refusal is typed (o23.7) — callers decide on the variant, never on text.
    NotClaimed { step: SubmitStep, refusal: Refusal },
    /// `KillUserProcesses` is not `b false` (o 13.3): nothing claimed, and the profile's stamp was
    /// cleared — a run target no longer, until a connection test passes.
    KillUserProcesses { evidence: KupEvidence },
    /// Claimed (`.submitting`) but not enqueued: "submit interrupted", cancel only (o 3.3.9, o22.7).
    FailedAfterClaim { reason: String },
    /// The submit call's reply was lost or unreadable (a timeout, ssh exit 255, a broken reply):
    /// the server may have done anything up to the enqueue, so only the label call can tell.
    Unknown { reason: String },
}

impl SubmitOutcome {
    /// The attempt's failure for people; `None` for `Enqueued`.
    pub fn failure(&self) -> Option<String> {
        match self {
            SubmitOutcome::Enqueued { .. } => None,
            SubmitOutcome::NotClaimed { step, refusal } => {
                Some(format!("not submitted ({step:?} step; nothing is on the server): {refusal}"))
            }
            SubmitOutcome::KillUserProcesses { evidence } => Some(format!(
                "not submitted: KillUserProcesses on the server is not `b false` (busctl rc {}, stdout {:?}, stderr {:?}); \
                 the profile is no longer verified",
                evidence.rc, evidence.stdout, evidence.stderr
            )),
            SubmitOutcome::FailedAfterClaim { reason } => {
                Some(format!("submit interrupted on the server after its claim: {reason}"))
            }
            SubmitOutcome::Unknown { reason } => {
                Some(format!("submit outcome unknown (the server decides on the next check): {reason}"))
            }
        }
    }
}

/// What became of the input's `%pal` on one attempt (ADR-024 o item 14.2): the input's own
/// `nprocs` (`None`: it had no `%pal`), the `nprocs` uploaded, and whether the text was rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PalAlignment {
    pub input_nprocs: Option<u32>,
    pub nprocs: u32,
    /// The distinct CPUs of the attempt's core mask, the cap.
    pub mask_cpus: u32,
    pub rewritten: bool,
}

impl PalAlignment {
    /// The visible notice of a change, worded like the local run's log line; `None` when the
    /// input was uploaded as it is.
    pub fn notice(&self) -> Option<String> {
        self.rewritten.then(|| {
            let was = self.input_nprocs.map_or("no %pal".to_string(), |n| format!("nprocs {n}"));
            format!(
                "[OrcaStudio] %pal nprocs aligned to {} (the server profile's core mask has {} CPUs; the input had {was})",
                self.nprocs, self.mask_cpus
            )
        })
    }
}

/// The input to upload for `mask` (ADR-024 o item 14.2): `%pal nprocs` aligned **downward only** —
/// `min(the input's nprocs, the distinct CPUs of the mask)`; no `%pal` → the distinct-CPU count, as a
/// local run. A small `%pal` is never raised (per-rank `%maxcore` multiplies with it). The text is
/// rewritten by the local run's own [`align_pal_nprocs`]. Post-condition (rule #9): exactly one
/// `%pal` directive, stating that `nprocs`. An unreadable `%pal` is an `Err`, never a guess.
pub fn align_remote_pal(input: &str, mask: &str) -> Result<(String, PalAlignment), String> {
    let ranges = parse_core_mask(mask).map_err(|why| format!("core mask {mask:?}: {why}"))?;
    let mask_cpus = u32::try_from(distinct_cpus(&ranges)).map_err(|_| format!("core mask {mask:?} names too many CPUs"))?;
    let input_nprocs = read_pal_nprocs(input)?;
    let nprocs = input_nprocs.map_or(mask_cpus, |n| n.min(mask_cpus));
    let (aligned, rewritten) = align_pal_nprocs(input, nprocs);
    let directives = aligned.lines().filter(|l| l.trim_start().to_ascii_lowercase().starts_with("%pal")).count();
    if directives != 1 || read_pal_nprocs(&aligned)? != Some(nprocs) {
        return Err(format!("after aligning %pal to {nprocs}, the input holds {directives} %pal directive(s), not exactly one stating it"));
    }
    Ok((aligned, PalAlignment { input_nprocs, nprocs, mask_cpus, rewritten }))
}

/// One submit or retry attempt: what the server did, and what became of the input's `%pal`.
/// `submit_job` and `retry_remote_submit` return `pal.notice()` with the outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubmitAttempt {
    pub outcome: SubmitOutcome,
    pub pal: PalAlignment,
    /// The attempt's own write made the row pending (a slot refusal **and** `record_attempt` matched
    /// the row, ADR-024 o23.5): only then is it the pending submit's first counted refusal (o23.4). Not
    /// on the wire (`SubmitResponse` carries `outcome` and `pal`).
    #[serde(skip)]
    pub made_pending: bool,
    /// The submit-time memory and disk check (ADR-024 o26.6, o26.13.2): `None` when everything
    /// fits or the attempt never reached the server's facts. Separate from `pal.notice()`.
    pub memory_notice: Option<String>,
}

/// Everything steps 3–6 need, fixed by the persist step (or read back for a retry or a re-check).
pub(crate) struct SubmitPlan {
    pub(crate) job_id: String,
    pub(crate) profile_id: String,
    pub(crate) coords: RemoteCoordinates,
    pub(crate) root: String,
    pub(crate) local_dir: PathBuf,
    pub(crate) upload_bytes: u64,
    pub(crate) args: SubmitArgs,
    pub(crate) pal: PalAlignment,
}

/// Submit draft `job_id` to profile `profile_id` (ADR-024 o item 3; the table in the module doc).
/// `data_dir` holds the local job dirs (`<data_dir>/jobs/<id>`, rule #3); `sink` gets the
/// `job:status` a write of the pending flag owes. An `Err` is a refusal before anything was
/// written, or a database failure; every outcome after the persist step is an `Ok`.
pub fn submit_remote(
    db: &DbState,
    runner: &dyn CommandRunner,
    sink: &dyn PollerSink,
    data_dir: &Path,
    job_id: &str,
    profile_id: &str,
) -> Result<SubmitAttempt, AppError> {
    let plan = persist_submit(db, data_dir, job_id, profile_id, None)?;
    upload_and_submit(db, runner, sink, &plan)
}

/// [`submit_remote`] for an automatic retry (ADR-024 o29 item 5): `expected` is the upload set the
/// retry must carry — `(name, sha256)` of the same-named files in the lost job's local dir. Checked
/// inside the persist transaction, before its write ([`UploadSet::check`]): a retry whose derived
/// upload differs (the profile's mask changed since the decision, or the copy is wrong) stays a
/// `draft`, its `error_message` says why, and nothing reaches the server.
pub(crate) fn submit_remote_expecting(
    db: &DbState,
    runner: &dyn CommandRunner,
    sink: &dyn PollerSink,
    data_dir: &Path,
    job_id: &str,
    profile_id: &str,
    expected: &[(String, String)],
) -> Result<SubmitAttempt, AppError> {
    let plan = persist_submit(db, data_dir, job_id, profile_id, Some(expected))?;
    upload_and_submit(db, runner, sink, &plan)
}

/// The upload-set post-condition of an automatic retry's persist step (ADR-024 o29 item 5, rule #9).
pub(crate) struct UploadSet;

impl UploadSet {
    /// `files` — what the persist step will upload, as `submit_args` listed and hashed the local dir —
    /// must be exactly `expected`, name for name and sha256 for sha256. `Err` says how they differ.
    pub(crate) fn check(files: &[crate::remote::sync::FileDigest], expected: &[(String, String)]) -> Result<(), String> {
        let derived: std::collections::BTreeMap<&str, Option<&str>> = files
            .iter()
            .map(|f| {
                let sha = match &f.digest {
                    Digest::Sha256(hex) => Some(hex.as_str()),
                    Digest::Symlink(_) => None,
                };
                (f.name.as_str(), sha)
            })
            .collect();
        let wanted: std::collections::BTreeMap<&str, &str> = expected.iter().map(|(n, h)| (n.as_str(), h.as_str())).collect();
        let missing: Vec<&str> = wanted.keys().filter(|n| !derived.contains_key(*n)).copied().collect();
        let extra: Vec<&str> = derived.keys().filter(|n| !wanted.contains_key(*n)).copied().collect();
        let differing: Vec<&str> =
            wanted.iter().filter(|(n, h)| derived.get(*n).is_some_and(|got| *got != Some(**h))).map(|(n, _)| *n).collect();
        if missing.is_empty() && extra.is_empty() && differing.is_empty() {
            return Ok(());
        }
        Err(format!(
            "the retry's upload set is not the lost job's (missing [{}], extra [{}], differing [{}])",
            missing.join(" "),
            extra.join(" "),
            differing.join(" ")
        ))
    }
}

/// The run-target gate (n item 2): `verified_at` gates new submits and retries only (n 6a). Also the
/// gate of the read-only `fitted_maxcore` command (o27.12.4), so a fan-out is fitted only for a
/// profile the submit would accept.
pub(crate) fn run_target(profile: &ServerProfile) -> Result<&str, AppError> {
    is_run_target(profile)
        .map_err(|why| AppError::Backend(format!("server profile {} is not a run target: {why}", profile.name)))?;
    if profile.slot_count != 1 {
        return Err(AppError::Backend(format!("server profile {}: {} slots, only 1 is supported (n item 1)", profile.name, profile.slot_count)));
    }
    validate_host(&profile.host).map_err(|e| AppError::Invalid(e.to_string()))?;
    profile
        .core_mask
        .as_deref()
        .ok_or_else(|| AppError::Backend(format!("server profile {} has no core mask", profile.name)))
}

/// Steps 1–2: the checks that need no ssh, then the coordinates persisted with `queued` in one
/// transaction (o 3.1). Holds the database lock throughout, so the profile read, the run-target
/// check and the write are one atomic step: an edit cannot slip between them. One of the two
/// draft→queued writes, so it carries the Claude-draft target check (ADR-027 M4d amendment, item 6;
/// `mcp::steps::refuse_target_mismatch_conn`, requested `Some(profile_id)`).
///
/// `expected` (an automatic retry's, ADR-024 o29 item 5): the upload set is checked against it
/// inside the transaction, before the write. A mismatch drops the transaction — the row stays a
/// `draft` with no coordinates — and a **separate** write puts why into its `error_message`.
fn persist_submit(
    db: &DbState,
    data_dir: &Path,
    job_id: &str,
    profile_id: &str,
    expected: Option<&[(String, String)]>,
) -> Result<SubmitPlan, AppError> {
    let conn = db.lock()?;
    let tx = conn.unchecked_transaction()?;
    let job = get_job_conn(&tx, job_id)?;
    if job.status != JobStatus::Draft {
        return Err(AppError::Backend(format!("job {job_id} is '{}'; only draft jobs can be submitted", job.status.as_str())));
    }
    if coordinates(&job)?.is_some() {
        return Err(AppError::Backend(format!("job {job_id} already has remote coordinates")));
    }
    // ADR-027 M4d amendment, item 6: a Claude draft is persisted only on its stored target, checked
    // on the row this transaction just read (Anton's retarget may have changed it since
    // `submit_job`'s check). Only a mismatch refuses: a NULL target (a pre-v25 original's automatic
    // retry) passes, and a deleted stored profile asked for by its own id falls to the `NotFound` below.
    refuse_target_mismatch_conn(&tx, &job, Some(profile_id))?;
    let profile = get_profile_conn(&tx, profile_id)?;
    let mask = run_target(&profile)?;
    let root = profile.remote_scratch_dir.clone();
    let coords = RemoteCoordinates {
        host: profile.host.clone(),
        job_dir: remote_job_dir(&root, job_id).map_err(|e| AppError::Invalid(e.to_string()))?,
        socket: slot_socket_path(&root, 0),
    };
    let (local_dir, pal) = write_local_dir(&tx, data_dir, &job, mask)?;
    let (args, upload_bytes) = submit_args(&root, job_id, &coords, mask, &profile.remote_orca_path, &local_dir)?;
    let local = local_dir.to_str().ok_or_else(|| AppError::Internal(format!("local job dir {local_dir:?} is not UTF-8")))?;
    if let Some(expected) = expected {
        if let Err(why) = UploadSet::check(&args.files, expected) {
            drop(tx);
            let message = format!("Not submitted: {why}; the automatic retry stays a draft.");
            conn.execute(
                "UPDATE jobs SET error_message = ?1 WHERE id = ?2 AND status = 'draft' AND remote_host IS NULL",
                params![message, job_id],
            )?;
            return Err(AppError::Conflict(format!("job {job_id}: {why}")));
        }
    }

    let updated = tx.execute(
        "UPDATE jobs SET status = 'queued', backend_id = ?1, remote_host = ?2, remote_job_dir = ?3, \
         remote_socket = ?4, job_dir = ?5, error_message = NULL \
         WHERE id = ?6 AND status = 'draft' AND remote_host IS NULL",
        params![profile_id, coords.host, coords.job_dir, coords.socket, local, job_id],
    )?;
    if updated != 1 {
        return Err(AppError::Conflict(format!("job {job_id} changed while it was being submitted")));
    }
    tx.commit()?;
    Ok(SubmitPlan { job_id: job_id.to_string(), profile_id: profile_id.to_string(), coords, root, local_dir, upload_bytes, args, pal })
}

/// The local job dir of one attempt: the input from `jobs.input_content` (the user's original, never
/// the last upload) with `%pal` aligned to **this attempt's** mask, and the aux files — written
/// before anything is listed, so the local dir = the uploaded bytes = the hashed list (o 14.2). A
/// file is rewritten only when its bytes differ (o23.13.5), so a re-check every period writes nothing
/// locally while the plan is unchanged.
fn write_local_dir(conn: &rusqlite::Connection, data_dir: &Path, job: &Job, mask: &str) -> Result<(PathBuf, PalAlignment), AppError> {
    let (input, pal) = align_remote_pal(&job.input_content, mask)
        .map_err(|e| AppError::Backend(format!("cannot submit job {}: {e}", job.id)))?;
    let aux = read_aux_files(conn, &job.id)?;
    Ok((prepare_job_dir_with(data_dir, &job.id, &input, &aux, write_if_changed)?, pal))
}

/// Write `bytes` to `path` unless it already holds exactly them (o23.13.5). A file that cannot be
/// read is written (and that write's error is the answer).
fn write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    match std::fs::read(path) {
        Ok(existing) if existing == bytes => Ok(()),
        _ => std::fs::write(path, bytes),
    }
}

/// The submit call's values for the local dir's files, and the bytes the upload will carry. More
/// than 1000 files, a name outside the path rule, or anything but a regular file refuses here,
/// before any ssh (`upload_expected`).
fn submit_args(
    root: &str,
    job_id: &str,
    coords: &RemoteCoordinates,
    mask: &str,
    orca_path: &str,
    local_dir: &Path,
) -> Result<(SubmitArgs, u64), AppError> {
    let files = upload_expected(local_dir).map_err(|e| AppError::Backend(format!("cannot upload {local_dir:?}: {e}")))?;
    let mut bytes = 0u64;
    for f in &files {
        bytes += std::fs::metadata(local_dir.join(&f.name))?.len();
    }
    let args = SubmitArgs::new(root, job_id, &coords.socket, mask, orca_path, files)
        .map_err(|e| AppError::Backend(format!("cannot submit job {job_id}: {e}")))?;
    if args.job_dir != coords.job_dir {
        return Err(AppError::Internal(format!("job {job_id}: submit values name {:?}, the coordinates {:?}", args.job_dir, coords.job_dir)));
    }
    Ok((args, bytes))
}

/// Steps 3–6 of a submit the user started, then the one write they allow (`error_message`, the
/// pending flag of [`PendingWrite::after_user_attempt`]; the stamp only for `RefusedKup`). The
/// outcome is returned whatever the write found: it says what the server did; `made_pending` says
/// whether the write took the flag (rule #9: a 0-row write made nothing pending).
///
/// **The memory and disk check** (ADR-024 o26.6, o26.13.2) rides here, on the submits the user
/// started only (the poller's pending re-check and re-enqueue have their own paths): the estimate of
/// the job's input on the plan's mask ([`memory_inputs`], read before any ssh) against the facts of
/// the ready step's last prepare, as a `memory_notice` beside the `%pal` notice. **Never a refusal**:
/// it is computed after the attempt and changes nothing the attempt did.
fn upload_and_submit(db: &DbState, runner: &dyn CommandRunner, sink: &dyn PollerSink, plan: &SubmitPlan) -> Result<SubmitAttempt, AppError> {
    let memory = memory_inputs(db, plan);
    let (outcome, facts) = run_submit_steps(runner, plan);
    let pending = PendingWrite::after_user_attempt(&outcome);
    let written = record_attempt(db, sink, plan, &outcome, pending)?;
    let memory_notice = facts.and_then(|facts| match &memory {
        Ok((estimate, other_live)) => submit_memory_notice(estimate, &facts, *other_live),
        Err(why) => Some(format!("[OrcaStudio] memory not checked: {why}.")),
    });
    Ok(SubmitAttempt { outcome, pal: plan.pal, made_pending: written && pending == PendingWrite::Set, memory_notice })
}

/// What the submit-time memory check needs from the database, read in one short lock before any
/// ssh: the estimate of the job's input (`jobs.input_content`, the user's original) on the plan's
/// core mask — the same [`estimate`] the New Job screen calls — and how many **other** live remote
/// jobs of ours the profile has (o26.13.2). An `Err` is a database failure, reported in the notice,
/// never a refusal.
fn memory_inputs(db: &DbState, plan: &SubmitPlan) -> Result<(Result<crate::memory::Estimate, String>, usize), String> {
    let conn = db.lock().map_err(|e| e.to_string())?;
    let job = get_job_conn(&conn, &plan.job_id).map_err(|e| e.to_string())?;
    let others = live_remote_jobs(&conn, &plan.profile_id).map_err(|e| e.to_string())?;
    let others = others.iter().filter(|id| **id != plan.job_id).count();
    Ok((estimate(&job.input_content, RankRule::Remote { core_mask: &plan.args.core_mask }), others))
}

/// Whether a submit the user started — or one the poller started for an automatic retry (o29, amending
/// o23.1) — becomes **pending** (ADR-024 o23.1): only when the slot check answered that it blocks it —
/// slot busy or slot check error. Every other outcome is what it was.
pub(crate) fn makes_pending(outcome: &SubmitOutcome) -> bool {
    matches!(
        outcome,
        SubmitOutcome::NotClaimed { step: SubmitStep::Submit, refusal: Refusal::Blocked { .. } | Refusal::SlotCheckFailed(_) }
    )
}

/// What an attempt's write does to `jobs.submit_pending_since` (ADR-024 o23.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingWrite {
    /// `COALESCE(submit_pending_since, now)`: the pending state starts, or keeps its first time.
    Set,
    /// Unchanged.
    Keep,
    /// NULL: the pending state ends.
    Clear,
}

impl PendingWrite {
    /// A submit the user started (Create & Run, Retry submit) or an automatic retry's first submit
    /// (o29 item 4, the same path): a slot refusal makes it pending; an enqueue clears it; anything
    /// else leaves it as it is (NULL — a retry is refused on a pending row, o23.8).
    pub(crate) fn after_user_attempt(outcome: &SubmitOutcome) -> PendingWrite {
        if makes_pending(outcome) {
            PendingWrite::Set
        } else if matches!(outcome, SubmitOutcome::Enqueued { .. }) {
            PendingWrite::Clear
        } else {
            PendingWrite::Keep
        }
    }

    fn sql(self) -> &'static str {
        match self {
            PendingWrite::Set => "set",
            PendingWrite::Keep => "keep",
            PendingWrite::Clear => "clear",
        }
    }
}

/// The read-only half of [`ready_server`]: one prepare call, and `Err` when anything is missing —
/// no install, nothing written on the server. A stopped delivery readies this way (ADR-024 o22.12.3),
/// so a stopped job causes no server write on any period.
pub(crate) fn check_ready(runner: &dyn CommandRunner, host: &str, root: &str, job_dir: &str) -> Result<(), String> {
    let sent = PrepareArgs::new(root, job_dir).map_err(|e| e.to_string())?;
    let (prepared, _) = prepare_call(runner, host, &sent)?;
    if prepared.ready() {
        return Ok(());
    }
    Err(format!(
        "prepare: the server is not ready (not hashing right {:?}, bin/ {}, tsp/ {}); a stopped delivery installs nothing",
        prepared.missing(),
        prepared.bin_exists,
        prepared.tsp_exists
    ))
}

/// Steps 3–4, shared by submit, retry, a cancel's delivery and a sweep (o22.4.2, o22.13.3): the read-only prepare call; when `bin/`,
/// `tsp/` or any uploaded script is missing, the install call and then the prepare call again —
/// every script must now hash right (the post-condition, rule #9). Which step failed, and why. On
/// success, the host facts of its **last** prepare call (o26.6) — each `None` when unread; only the
/// submit the user started reads them, every other caller ignores them.
pub(crate) fn ready_server(runner: &dyn CommandRunner, host: &str, root: &str, job_dir: &str) -> Result<SubmitHostFacts, (SubmitStep, String)> {
    let sent = PrepareArgs::new(root, job_dir).map_err(|e| (SubmitStep::Prepare, e.to_string()))?;
    let (first, facts) = prepare_call(runner, host, &sent).map_err(|r| (SubmitStep::Prepare, r))?;
    if first.ready() {
        return Ok(facts);
    }
    install_call(runner, host, root).map_err(|r| (SubmitStep::Install, r))?;
    match prepare_call(runner, host, &sent) {
        Ok((after, facts)) if after.ready() => Ok(facts),
        Ok((after, _)) => Err((
            SubmitStep::Install,
            format!(
                "after the install the server is not ready: not hashing right {:?}, bin/ {}, tsp/ {}",
                after.missing(),
                after.bin_exists,
                after.tsp_exists
            ),
        )),
        Err(reason) => Err((SubmitStep::Install, format!("after the install: {reason}"))),
    }
}

/// A failed step before the submit call, for people: nothing was claimed.
pub(crate) fn not_claimed(step: SubmitStep, reason: String) -> SubmitOutcome {
    SubmitOutcome::NotClaimed { step, refusal: Refusal::Other(reason) }
}

/// Steps 3–6 over ssh; no database access. The first failing step ends the attempt. With the
/// outcome, the host facts of the ready step (o26.6) — `None` when it did not get that far.
fn run_submit_steps(runner: &dyn CommandRunner, plan: &SubmitPlan) -> (SubmitOutcome, Option<SubmitHostFacts>) {
    let host = plan.coords.host.as_str();

    // 3–4. Prepare; install what is missing; prepare again (o 3.2, 13.1, 14.1).
    let facts = match ready_server(runner, host, &plan.root, &plan.coords.job_dir) {
        Ok(facts) => facts,
        Err((step, reason)) => return (not_claimed(step, reason), None),
    };

    // 5. The upload.
    if let Err(reason) = upload(runner, plan) {
        return (not_claimed(SubmitStep::Upload, reason), Some(facts));
    }

    // 6. The one atomic submit call (o 3.3).
    (submit_call(runner, plan), Some(facts))
}

/// Step 6, the one atomic submit call (o 3.3), and what it said: the typed refusals of o23.7 as
/// `NotClaimed { step: Submit, .. }`; a reply that was lost or could not be read is `Unknown` — the
/// caller tells the two apart by the call's own contact (the pending re-check, o23.13.4).
pub(crate) fn submit_call(runner: &dyn CommandRunner, plan: &SubmitPlan) -> SubmitOutcome {
    let sent = &plan.args;
    let values = match sent.values() {
        Ok(values) => values,
        Err(e) => return not_claimed(SubmitStep::Submit, e.to_string()),
    };
    match call(runner, &plan.coords.host, "submit", SUBMIT, &values, SUBMIT_TIMEOUT, |out| parse_submit_reply(out, sent)) {
        Ok(SubmitReply::Enqueued(tsp_id)) => SubmitOutcome::Enqueued { tsp_id },
        Ok(SubmitReply::Refused(refusal)) => SubmitOutcome::NotClaimed { step: SubmitStep::Submit, refusal },
        Ok(SubmitReply::RefusedKup(evidence)) => SubmitOutcome::KillUserProcesses { evidence },
        Ok(SubmitReply::FailedAfterClaim(reason)) => SubmitOutcome::FailedAfterClaim { reason },
        Err(reason) => SubmitOutcome::Unknown { reason },
    }
}

/// `rsync -a --checksum --mkpath` of the local job dir into the recorded remote job dir.
pub(crate) fn upload(runner: &dyn CommandRunner, plan: &SubmitPlan) -> Result<(), String> {
    let local = plan.local_dir.to_str().ok_or_else(|| format!("local job dir {:?} is not UTF-8", plan.local_dir))?;
    let argv = upload_argv(local, &plan.coords.host, &plan.coords.job_dir).map_err(|e| format!("upload: {e}"))?;
    let out = runner
        .run(RSYNC_PROGRAM, &argv, b"", upload_timeout(plan.upload_bytes))
        .map_err(|e| format!("upload: {e}"))?;
    if out.code != Some(0) {
        return Err(format!("upload: rsync exited with {}: {}", exit_text(&out), tail(&out.stderr)));
    }
    Ok(())
}

/// The one write after the ssh steps, guarded on the row still being this remote `queued` job: the
/// attempt's failure in `error_message` (NULL after `Enqueued`) and the pending flag as `pending`
/// says (o23.5: `Set` is `COALESCE(submit_pending_since, now)`, so a later refusal keeps the first
/// time), in **one** statement; and the profile's stamp cleared **only** for `KillUserProcesses`
/// (o 13.3), whatever the row. Returns whether the row took the write (rule #9: `false` — 0 rows —
/// is a row that changed under the attempt). When the message or the flag changed, `job:status`
/// is emitted through `sink` once the lock is released (o22.14.5's rule).
pub(crate) fn record_attempt(
    db: &DbState,
    sink: &dyn PollerSink,
    plan: &SubmitPlan,
    outcome: &SubmitOutcome,
    pending: PendingWrite,
) -> Result<bool, AppError> {
    let (written, emit) = {
        let conn = db.lock()?;
        let tx = conn.unchecked_transaction()?;
        if matches!(outcome, SubmitOutcome::KillUserProcesses { .. }) {
            clear_verified(&tx, &plan.profile_id)?;
        }
        let before = get_job_conn(&tx, &plan.job_id).ok();
        let written = tx.execute(
            "UPDATE jobs SET error_message = ?1, submit_pending_since = CASE ?4 \
               WHEN 'set' THEN COALESCE(submit_pending_since, datetime('now')) \
               WHEN 'clear' THEN NULL \
               ELSE submit_pending_since END \
             WHERE id = ?2 AND status = 'queued' AND remote_job_dir = ?3",
            params![outcome.failure(), plan.job_id, plan.coords.job_dir, pending.sql()],
        )?;
        let emit = match (written, before) {
            (1, Some(before)) => {
                let after = get_job_conn(&tx, &plan.job_id)?;
                let changed = before.error_message != after.error_message || before.submit_pending_since != after.submit_pending_since;
                changed.then_some(after.status)
            }
            _ => None,
        };
        tx.commit()?;
        (written == 1, emit)
    };
    if let Some(status) = emit {
        sink.status(&plan.job_id, status);
    }
    Ok(written)
}

// --- Label and retry ------------------------------------------------------------------------

/// What the read-only label call found for a remote `queued` job, and its label (o item 3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LabelReport {
    pub facts: LabelFacts,
    pub label: Label,
}

/// The label of remote job `job` (o item 3.4), by its recorded coordinates. Read-only: nothing on
/// the server or in the database changes.
pub fn label_remote(runner: &dyn CommandRunner, job: &Job) -> Result<LabelReport, AppError> {
    let coords = coordinates(job)?.ok_or_else(|| AppError::Backend(format!("job {} is not a remote job", job.id)))?;
    label_call(runner, &coords).map_err(AppError::Backend)
}

/// A remote `queued` job, its coordinates and its recorded root.
pub(crate) fn queued_remote(job: &Job) -> Result<(RemoteCoordinates, String), AppError> {
    let coords = coordinates(job)?.ok_or_else(|| AppError::Backend(format!("job {} is not a remote job", job.id)))?;
    if job.status != JobStatus::Queued {
        return Err(AppError::Backend(format!(
            "job {} is '{}': only a queued remote job can be retried",
            job.id,
            job.status.as_str()
        )));
    }
    let root = recorded_root(&coords, &job.id)?;
    Ok((coords, root))
}

/// Retry a remote job the label call finds **"not on the server"** (o 3.4) — never "submit
/// interrupted": that call may still be running on the server (o item 8) — and never a pending one
/// (o23.8: the poller re-checks it every period). The local input is
/// derived again from `jobs.input_content` with the profile's **current** mask (o 14.2: a retry after
/// a mask change uploads the new `nprocs`), then steps 3–6 run against the recorded coordinates. The
/// profile (by `backend_id`) must still be a run target with the recorded host and root (they cannot
/// change while the job is live, n 6b; checked again here). The label call comes first: until it
/// says "not on the server", nothing is written — not the row, not the local dir.
pub fn resubmit_remote(
    db: &DbState,
    runner: &dyn CommandRunner,
    sink: &dyn PollerSink,
    data_dir: &Path,
    job_id: &str,
) -> Result<SubmitAttempt, AppError> {
    // Read-only checks, then the label call; nothing is written until the server says "not on the
    // server" (verifier LOW-2: a refused retry leaves the local dir as it was).
    let coords = {
        let conn = db.lock()?;
        retry_checks(&conn, job_id)?.coords
    };
    let report = label_call(runner, &coords).map_err(AppError::Backend)?;
    if report.label != Label::NotOnServer {
        return Err(AppError::Backend(format!(
            "job {job_id} is {:?} on the server: only a job not on the server can be retried",
            report.label
        )));
    }
    let plan = {
        let conn = db.lock()?;
        let checked = retry_checks(&conn, job_id)?;
        plan_from(&conn, data_dir, &coords, checked)?
    };
    upload_and_submit(db, runner, sink, &plan)
}

/// The plan of a pending submit's re-check (ADR-024 o23.3.1): derived **exactly as a retry's**
/// ([`plan_checks`] + [`plan_from`]: the profile a run target with its stamp, host/root/socket
/// unchanged; the local dir from `input_content` with the profile's **current** mask, rewritten
/// only where the bytes differ) — minus the label call (`submit.sh`'s step 3 under the account lock
/// replaces it), and minus the retry's two predicates: the pending flag is why this runs, and a
/// cancel recorded after the step's own read is the next step's to deliver (o23.13.7). `coords` are
/// the step's own read. An `Err` is a refusal of the plan (it needs a person) or a local failure
/// (`AppError::Io` / `Database`, o23.13.2) — the caller tells them apart.
pub(crate) fn pending_plan(
    conn: &rusqlite::Connection,
    data_dir: &Path,
    job_id: &str,
    coords: &RemoteCoordinates,
) -> Result<SubmitPlan, AppError> {
    let job = get_job_conn(conn, job_id)?;
    let checked = plan_checks(conn, job)?;
    plan_from(conn, data_dir, coords, checked)
}

/// What the re-enqueue's plan binding found (ADR-024 o25.4, o25.14.1–2).
pub(crate) enum ReEnqueuePlan {
    /// The local job dir is exactly the current mask's derivation — the bytes the enqueuing attempt
    /// uploaded: send this list (the plan's args are the re-enqueue form).
    Send(SubmitPlan),
    /// It is not: the profile changed since the submit (or the local files did). Never sent; the job
    /// is finalised `failed` with [`ProfileChanged::message`].
    Changed(ProfileChanged),
}

/// How the current derivation differs from the local job dir (names, sorted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfileChanged {
    /// Derived now, not in the local dir.
    pub(crate) missing: Vec<String>,
    /// In the local dir, not derived now.
    pub(crate) extra: Vec<String>,
    /// In both, with other bytes.
    pub(crate) differing: Vec<String>,
}

impl ProfileChanged {
    /// The row's terminal text (o25.14.2). The digest binds only the uploaded bytes — the aligned
    /// `%pal` count — so when only `input.inp` differs it is the core count; any other difference is
    /// named as it is, never guessed.
    pub(crate) fn message(&self) -> String {
        if self.missing.is_empty() && self.extra.is_empty() && self.differing == ["input.inp"] {
            "Never started on the server, and the core count of the profile changed since it was submitted (the \
             input's %pal no longer matches); start it again as a new job."
                .to_string()
        } else {
            format!(
                "Never started on the server, and its local files no longer match the ones submitted (missing [{}], \
                 extra [{}], differing [{}]); start it again as a new job.",
                self.missing.join(" "),
                self.extra.join(" "),
                self.differing.join(" ")
            )
        }
    }
}

/// Why no re-enqueue plan was made (o25.14.1–3).
#[derive(Debug)]
pub(crate) enum ReEnqueueRefusal {
    /// The profile is not a run target (its stamp cleared by an edit, a failed connection test or a
    /// `refused-kup`): a wait, not an end — no ssh call; the next step after a passing test goes on.
    Unverified(String),
    /// This machine's database or file system failed: the step's `CheckFailed`, nothing counted.
    Local(AppError),
    /// Any other refusal of the plan (the job no longer a queued remote job of this profile, the host
    /// or root moved, the input unreadable): it needs a person — `failed`.
    Refused(AppError),
}

impl From<AppError> for ReEnqueueRefusal {
    fn from(e: AppError) -> Self {
        match e {
            e @ (AppError::Io(_) | AppError::Database(_)) => ReEnqueueRefusal::Local(e),
            e => ReEnqueueRefusal::Refused(e),
        }
    }
}

/// The re-enqueue's plan (ADR-024 o25.4 as o25.14.1 decides it): the run target's checks
/// ([`plan_checks`]: host/root/socket unchanged), the input derived **in memory** with the profile's
/// **current** mask — as [`plan_from`] would derive it, but [`write_local_dir`] is not called — and
/// compared, digest for digest, with the local job dir as it stands (which holds exactly the bytes
/// the enqueuing attempt uploaded). Equal → that list, in the re-enqueue form; different →
/// [`ReEnqueuePlan::Changed`]. **Nothing is written**, locally or on the server.
pub(crate) fn reenqueue_plan(
    conn: &rusqlite::Connection,
    data_dir: &Path,
    job_id: &str,
    coords: &RemoteCoordinates,
) -> Result<ReEnqueuePlan, ReEnqueueRefusal> {
    let job = get_job_conn(conn, job_id)?;
    // The profile a run target first (o25.14.3): an unverified one is a wait.
    let profile_id = job.backend_id.clone().ok_or_else(|| AppError::Backend(format!("job {job_id} names no server profile")))?;
    let profile = get_profile_conn(conn, &profile_id)?;
    if let Err(why) = is_run_target(&profile) {
        return Err(ReEnqueueRefusal::Unverified(format!("server profile {} is not a run target: {why}", profile.name)));
    }
    let Checked { job, coords: now, root, profile_id, profile } = plan_checks(conn, job)?;
    if now != *coords {
        return Err(AppError::Conflict(format!("job {job_id} changed during the re-enqueue")).into());
    }
    let mask = run_target(&profile)?.to_string();
    let local_dir = data_dir.join("jobs").join(job_id);
    if job.job_dir.as_deref() != local_dir.to_str() {
        return Err(AppError::Internal(format!("job {job_id}: recorded local dir {:?} is not {local_dir:?}", job.job_dir)).into());
    }

    // The current derivation, in memory.
    let (input, pal) = align_remote_pal(&job.input_content, &mask)
        .map_err(|e| AppError::Backend(format!("cannot re-enqueue job {job_id}: {e}")))?;
    let aux = read_aux_files(conn, job_id)?;
    let derived: std::collections::BTreeMap<&str, String> =
        job_dir_files(&input, &aux)?.into_iter().map(|(name, bytes)| (name, sha256_of(bytes))).collect();

    // The local dir as it stands. A listing that fails is this machine's (o23.13.2).
    let local = upload_expected(&local_dir).map_err(|e| ReEnqueueRefusal::Local(AppError::Backend(format!("local job dir {local_dir:?}: {e}"))))?;
    let here: std::collections::BTreeMap<&str, &Digest> = local.iter().map(|f| (f.name.as_str(), &f.digest)).collect();
    let mut changed = ProfileChanged { missing: Vec::new(), extra: Vec::new(), differing: Vec::new() };
    for (name, sha) in &derived {
        match here.get(name) {
            None => changed.missing.push(name.to_string()),
            Some(Digest::Sha256(hex)) if hex == sha => {}
            Some(_) => changed.differing.push(name.to_string()),
        }
    }
    changed.extra = here.keys().filter(|name| !derived.contains_key(*name)).map(|n| n.to_string()).collect();
    if !(changed.missing.is_empty() && changed.extra.is_empty() && changed.differing.is_empty()) {
        return Ok(ReEnqueuePlan::Changed(changed));
    }

    let upload_bytes = aux.iter().map(|(_, c)| c.len() as u64).sum::<u64>() + input.len() as u64;
    let args = SubmitArgs::new(&root, job_id, &now.socket, &mask, &profile.remote_orca_path, local)
        .map_err(|e| AppError::Backend(format!("cannot re-enqueue job {job_id}: {e}")))?
        .reenqueue();
    if args.job_dir != now.job_dir {
        return Err(AppError::Internal(format!("job {job_id}: re-enqueue values name {:?}, the coordinates {:?}", args.job_dir, now.job_dir)).into());
    }
    Ok(ReEnqueuePlan::Send(SubmitPlan { job_id: job_id.to_string(), profile_id, coords: now, root, local_dir, upload_bytes, args, pal }))
}

/// Lowercase hex sha256 of `bytes` — the digest `upload_expected` lists for a file.
pub(crate) fn sha256_of(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// One more attempt's plan for a checked job, by the profile's **current** mask (o 14.2): the local
/// dir derived again and its files listed and hashed. `coords` were read before the caller's ssh
/// calls: a row whose coordinates changed since is a conflict, and nothing is written.
fn plan_from(conn: &rusqlite::Connection, data_dir: &Path, coords: &RemoteCoordinates, checked: Checked) -> Result<SubmitPlan, AppError> {
    let Checked { job, coords: now, root, profile_id, profile } = checked;
    let job_id = job.id.as_str();
    if now != *coords {
        return Err(AppError::Conflict(format!("job {job_id} changed during the retry")));
    }
    let mask = run_target(&profile)?.to_string();
    let (local_dir, pal) = write_local_dir(conn, data_dir, &job, &mask)?;
    if job.job_dir.as_deref() != local_dir.to_str() {
        return Err(AppError::Internal(format!("job {job_id}: recorded local dir {:?} is not {local_dir:?}", job.job_dir)));
    }
    let (args, upload_bytes) = submit_args(&root, job_id, &now, &mask, &profile.remote_orca_path, &local_dir)?;
    Ok(SubmitPlan { job_id: job_id.to_string(), profile_id, coords: now, root, local_dir, upload_bytes, args, pal })
}

/// What [`plan_checks`] found: the job, its coordinates and root, its profile id and profile.
struct Checked {
    job: Job,
    coords: RemoteCoordinates,
    root: String,
    profile_id: String,
    profile: ServerProfile,
}

/// A retry's read-only preconditions: no cancel pending (o22.8: "undo the cancel first"), no submit
/// pending (o23.8: the poller re-checks it), then [`plan_checks`].
fn retry_checks(conn: &rusqlite::Connection, job_id: &str) -> Result<Checked, AppError> {
    let job = get_job_conn(conn, job_id)?;
    crate::commands::jobs::refuse_while_cancel_pending(conn, job_id)?;
    if job.submit_pending_since.is_some() {
        return Err(AppError::Backend(format!(
            "job {job_id}: a submit is pending; the slot is re-checked every period"
        )));
    }
    plan_checks(conn, job)
}

/// The plan's read-only preconditions, shared by a retry and a pending re-check: a remote `queued`
/// job, its profile a run target with the recorded host and root.
fn plan_checks(conn: &rusqlite::Connection, job: Job) -> Result<Checked, AppError> {
    let job_id = job.id.clone();
    let (coords, root) = queued_remote(&job)?;
    let profile_id = job.backend_id.clone().ok_or_else(|| AppError::Backend(format!("job {job_id} names no server profile")))?;
    let profile = get_profile_conn(conn, &profile_id)?;
    run_target(&profile)?;
    if profile.host != coords.host || profile.remote_scratch_dir != root || slot_socket_path(&root, 0) != coords.socket {
        return Err(AppError::Conflict(format!(
            "job {job_id} was submitted to {}:{root}; server profile {} is now {}:{}",
            coords.host, profile.name, profile.host, profile.remote_scratch_dir
        )));
    }
    Ok(Checked { job, coords, root, profile_id, profile })
}

// --- The trampoline and mkjob (a cancel's delivery, a sweep) ----------------------------------

/// The bound on one trampoline call. Derived with margin: ssh's 10 s connect + the `realpath` and
/// `sha256sum` checks at `timeout -k 1 5` (6 s each) + the script's budget (`run.sh` `BUDGET`: cancel
/// 20 s, collect 15 s) + its 1 s kill-after = 43 s at worst.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(60);

/// Why a trampoline call did not run its script: the script is not installed (an app upgrade
/// changed its sha, ADR-024 o25.7), or anything else — a transport failure, a broken reply, a
/// refusal. Both read as text where the caller only reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunError {
    NotInstalled(String),
    Other(String),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::NotInstalled(why) | RunError::Other(why) => f.write_str(why),
        }
    }
}

impl From<RunError> for String {
    fn from(e: RunError) -> String {
        e.to_string()
    }
}

/// Run an uploaded job script through the trampoline (o 14.1) and return its rc and streams.
/// `Refused` and `NotInstalled` are errors here; `NotInstalled` is its own kind, so the ordinary
/// status step can ready the server and collect once more (o25.7).
fn run_call(runner: &dyn CommandRunner, host: &str, sent: &RunArgs) -> Result<(u8, Vec<u8>, Vec<u8>), RunError> {
    let what = format!("run {}", sent.name);
    match call(runner, host, &what, RUN, &sent.values(), RUN_TIMEOUT, |out| parse_run_reply(out, sent)).map_err(RunError::Other)? {
        RunReply::Ran { rc, stdout, stderr } => Ok((rc, stdout, stderr)),
        RunReply::NotInstalled => Err(RunError::NotInstalled(format!("{what}: the script is not installed"))),
        RunReply::Refused(reason) => Err(RunError::Other(format!("{what}: refused: {reason}"))),
    }
}

/// `mkdir -p <job dir>` and o item 1's shapes re-asserted after it, in one call (o 14.1).
pub(crate) fn mkjob_call(runner: &dyn CommandRunner, host: &str, root: &str, job_dir: &str) -> Result<(), String> {
    let sent = MkjobArgs::new(root, job_dir).map_err(|e| format!("mkjob: {e}"))?;
    call(runner, host, "mkjob", MKJOB, &sent.values(), CALL_TIMEOUT, |out| parse_mkjob_reply(out, &sent))
}

/// `cancel.sh cancel <job dir> <root>` through the trampoline, by the recorded coordinates: its rc
/// and stderr. A cancel's delivery and a sweep run it (o22.4.5, o22.13.3). An `Err` is a call that
/// did not run the script (transport, a broken reply, `not-installed`, refused).
pub(crate) fn cancel_call(runner: &dyn CommandRunner, coords: &RemoteCoordinates, root: &str) -> Result<(u8, Vec<u8>), String> {
    let sent = RunArgs::new(root, JobScript::Cancel, vec!["cancel".into(), coords.job_dir.clone(), root.to_string()])
        .map_err(|e| e.to_string())?;
    let (rc, _, stderr) = run_call(runner, &coords.host, &sent)?;
    Ok((rc, stderr))
}

/// `cancel.sh sweep <job dir> <root>` through the trampoline (ADR-024 o25.2): the orphan sweep of a
/// `Lost` job, which re-checks row 8 in shell first and never publishes `.cancelled`. Its rc (0
/// swept or nothing to sweep; [`SWEEP_WRAPPER_ALIVE`]; [`SWEEP_NOT_ROW_8`]; 2/3 a usage error or a
/// fact it could not read), stdout and stderr. An `Err` is a call that did not run the script.
pub(crate) fn sweep_call(runner: &dyn CommandRunner, coords: &RemoteCoordinates, root: &str) -> Result<(u8, Vec<u8>, Vec<u8>), String> {
    let sent = RunArgs::new(root, JobScript::Cancel, vec!["sweep".into(), coords.job_dir.clone(), root.to_string()])
        .map_err(|e| e.to_string())?;
    Ok(run_call(runner, &coords.host, &sent)?)
}

/// `cancel.sh sweep`'s exit when the wrapper reads alive and ours in this boot (row 7, not row 8):
/// it signalled nothing; the next classify decides (o25.2, o25.14.6: not counted).
pub(crate) const SWEEP_WRAPPER_ALIVE: u8 = 4;

/// `cancel.sh sweep`'s exit when row 8 no longer holds for another reason (no parsable `.started`,
/// or `.exit_code` / `.cancelled` exists): it signalled nothing; the next classify decides.
pub(crate) const SWEEP_NOT_ROW_8: u8 = 5;

/// One collect (through the trampoline) + `classify`, with the one retake the classifier may ask
/// for. The snapshot is the trampoline's `stdout` payload, verbatim; a complete snapshot from a
/// collector that exited non-zero is not trusted. The slot socket is the recorded one; the collector
/// adds the `.enqueued` socket itself (o item 4). The re-enqueue count is the snapshot's own
/// (`.reenqueue-1`, ADR-024 o25.3), never a constant.
pub(crate) fn collect_and_classify(runner: &dyn CommandRunner, coords: &RemoteCoordinates, root: &str) -> Result<Outcome, String> {
    collect_once(runner, coords, root).map_err(String::from)
}

/// [`collect_and_classify`], telling a not-installed collector apart (o25.7).
fn collect_once(runner: &dyn CommandRunner, coords: &RemoteCoordinates, root: &str) -> Result<Outcome, RunError> {
    let identity = JobIdentity { job_dir: coords.job_dir.clone(), root: root.to_string() };
    let slots = [coords.socket.clone()];
    let mut argv = vec![coords.job_dir.clone()];
    argv.extend(slots.iter().cloned());
    let sent = RunArgs::new(root, JobScript::Collect, argv).map_err(|e| RunError::Other(e.to_string()))?;
    for attempt in [Attempt::First, Attempt::Retake] {
        let (rc, wire, stderr) = run_call(runner, &coords.host, &sent)?;
        let snapshot = parse_snapshot(&wire, identity.clone(), attempt, &slots)
            .map_err(|e| RunError::Other(format!("collect (rc {rc}): {e}; stderr {:?}", tail(&stderr))))?;
        if rc != 0 {
            return Err(RunError::Other(format!("collect exited {rc} after a complete snapshot; not trusted")));
        }
        match classify(&snapshot, snapshot.reenqueue_claims).map_err(|e| RunError::Other(format!("classify: {e}")))? {
            Classification::Decided(outcome) => return Ok(outcome),
            Classification::Retake => continue,
        }
    }
    Err(RunError::Other("classify asked for a second retake".to_string()))
}

/// The ordinary status step's collect (ADR-024 o25.7): one collect + `classify`; when the collector
/// answers **not installed** (an app upgrade changed its sha, and nothing has readied the server
/// since), [`ready_server`] once and one more collect, in the same step. A second not-installed, or
/// a ready that fails, is the step's error, as any failed collect is.
pub(crate) fn collect_readying(runner: &dyn CommandRunner, coords: &RemoteCoordinates, root: &str) -> Result<Outcome, String> {
    match collect_once(runner, coords, root) {
        Err(RunError::NotInstalled(why)) => {
            ready_server(runner, &coords.host, root, &coords.job_dir)
                .map_err(|(step, reason)| format!("{why}; readying the server failed ({step:?} step): {reason}"))?;
            collect_and_classify(runner, coords, root)
        }
        other => other.map_err(String::from),
    }
}

/// The terminal write for a classifier `Cancelled` (row 4) — the poller's (ADR-024 o17, o22.6):
/// `cancelled`, `completed_at` stamped, `message` in `error_message` — only while the row is still
/// this remote job (its recorded job dir) in one of `from` (`queued`, `running` or `cancelling`). It clears a pending cancel (`cancel_requested_at`,
/// `cancel_sent_at`) and a pending submit (`submit_pending_since`) in the same statement (o22.2,
/// o23.5: the v21/v22 CHECKs fail a terminal write that keeps them). Returns the rows written (0 or 1).
/// A written row gets its real run times ([`crate::run_times::record_run_times_conn`], ADR-024 o28
/// item 4): a `Cancelled{started:false}` has no `.started` in the laptop's dir and gets no pair; the
/// evidence path's `Cancelled{started:true}` has its fetched `.started` (and `.exit_code`, if the
/// wrapper's trap published one).
pub(crate) fn mark_cancelled_conn(
    conn: &rusqlite::Connection,
    job_id: &str,
    coords: &RemoteCoordinates,
    message: &str,
    from: &[JobStatus],
) -> Result<usize, AppError> {
    let mut written = 0;
    for status in from {
        written += conn.execute(
            "UPDATE jobs SET status = 'cancelled', completed_at = datetime('now'), error_message = ?1, \
             cancel_requested_at = NULL, cancel_sent_at = NULL, submit_pending_since = NULL \
             WHERE id = ?2 AND status = ?3 AND remote_job_dir = ?4",
            params![message, job_id, status.as_str(), coords.job_dir],
        )?;
    }
    if written > 0 {
        crate::run_times::record_run_times_conn(conn, job_id);
    }
    Ok(written)
}

// --- The poller's calls: the live log and the fetch (unit 5.3 B2) ---------------------------------

/// The bound on one log poll, connect included (ADR-024 o16.5: short, ≤ 10 s). A poll that does
/// not answer in time is a failed poll: nothing changes, the next one tries again.
pub const POLL_LOG_TIMEOUT: Duration = Duration::from_secs(10);

/// One chunk of remote job `coords`' `output.out` from byte `offset` (o item 7): at most
/// `POLL_LOG_MAX_BYTES`, raw, with `parse_poll_reply`'s length post-condition. Read-only; it takes no
/// in-flight guard (o16.5). A transport failure, a refused reply or a broken post-condition is an
/// `Err` — the caller then changes nothing.
pub fn poll_log_remote(runner: &dyn CommandRunner, coords: &RemoteCoordinates, offset: u64) -> Result<LogChunk, String> {
    let sent = PollLogArgs::new(&coords.job_dir, offset).map_err(|e| format!("poll_log: {e}"))?;
    call(runner, &coords.host, "poll_log", POLL_LOG, &sent.values(), POLL_LOG_TIMEOUT, |out| parse_poll_reply(out, &sent))
}

/// The download's bound without the `.gbw`: the shared artifact list of one job. **Not measured** —
/// a floor chosen so a slow link is not killed mid-transfer; a killed download is a failed fetch,
/// retried on the next status check (o item 4's bound).
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(300);

/// The download's bound with the opt-in `.gbw` (o item 6: "the timeout scales with the expected
/// bytes"; a wavefunction can be hundreds of MB). **Not measured**, like [`FETCH_TIMEOUT`]; the
/// server's listing hashes the `.gbw` too, so it gets the same bound.
pub const FETCH_GBW_TIMEOUT: Duration = Duration::from_secs(1800);

/// Download remote job `coords`' files into `local_dir` and prove the copy (ADR-024 o item 6):
/// 1. `rsync -a --checksum <the shared filter> …` (never `--partial`, never `--delete`); rc 0;
/// 2. one read-only server call lists name + sha256 of every top-level entry the same filter selects
///    (`LIST`; Rust re-derives each selection, `parse_list_reply`);
/// 3. **the post-condition (rule #9):** the filter-selected local subset equals that listing, every
///    hash matching (`compare_download`; `.tsp-out/` left out on both sides).
///
/// An `Err` is a failed fetch — the row stays as it is and the caller counts a strike. Nothing here
/// decides the job's status; that is `detect_completion` over the files this proves (rule #6).
pub fn fetch_remote(runner: &dyn CommandRunner, coords: &RemoteCoordinates, local_dir: &Path, policy: FetchPolicy) -> Result<(), String> {
    let local = local_dir.to_str().ok_or_else(|| format!("local job dir {local_dir:?} is not UTF-8"))?;
    std::fs::create_dir_all(local_dir).map_err(|e| format!("local job dir {local_dir:?}: {e}"))?;
    let timeout = if policy.include_gbw { FETCH_GBW_TIMEOUT } else { FETCH_TIMEOUT };

    let argv = download_argv(&coords.host, &coords.job_dir, local, policy).map_err(|e| format!("download: {e}"))?;
    let out = runner.run(RSYNC_PROGRAM, &argv, b"", timeout).map_err(|e| format!("download: {e}"))?;
    if out.code != Some(0) {
        return Err(format!("download: rsync exited with {}: {}", exit_text(&out), tail(&out.stderr)));
    }

    let sent = ListArgs::new(&coords.job_dir, policy).map_err(|e| format!("list: {e}"))?;
    let server = call(runner, &coords.host, "list", LIST, &sent.values(), timeout, |out| parse_list_reply(out, &sent))?;
    let here = list_dir(local_dir, &|path| download_selects(path, policy)).map_err(|e| format!("local listing: {e}"))?;
    compare_download(&here, &server).map_err(|mismatch| mismatch.to_string())
}

#[cfg(test)]
pub(crate) mod tests;
