//! One automatic retry of a job lost to a server restart (ADR-024 o29, unit A8): the pure decision
//! with every refusal, the copy list and its post-condition, the Lost transaction's crash windows,
//! and the submit after the lost row's emit over a fake server. Each negative control is named at its
//! test (`ctl:<name>`) and is a source mutation that turns that test red.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::mcp::audit::audit_rows_conn;
use crate::models::job::JobStatus;
use crate::poller::evidence::Evidence;
use crate::poller::tests::{download, listing, lost, Remote};
use crate::poller::{Event, StatusStep};
use crate::remote::classify::Outcome;
use crate::remote::scripts::{INSTALL, LABEL, LIST, PREPARE, RUN, SUBMIT};
use crate::remote::ssh::{CommandRunner, SSH_PROGRAM};
use crate::remote::sync::RSYNC_PROGRAM;
use crate::ssh_backend::tests::{install_ok, label_reply, prepare_ready, ran, submit_reply, Reply, ENQUEUED, JOB, ROOT};

/// The lost job's input as the submit derived it for the `0-23` mask (`%pal` aligned, o 14.2).
const ALIGNED: &str = "! HF def2-SVP\n%pal nprocs 24 end\n";
/// A NEB product in `aux_files_json` (it travels there, o29 item 5).
const PRODUCT: &str = "2\nproduct\nH 0 0 0\nH 0 0 0.74\n";

// ---- the pure decision -----------------------------------------------------------------------

fn uni() -> ServerProfile {
    ServerProfile {
        id: "p1".into(),
        name: "uni".into(),
        host: "uni".into(),
        remote_orca_path: "/opt/orca/orca".into(),
        remote_scratch_dir: ROOT.into(),
        core_mask: Some("0-23".into()),
        orca_version: Some("6.1.1".into()),
        openmpi_version: None,
        core_count: Some(48),
        verified_at: Some("2026-12-12 08:00:00".into()),
        created_at: "2026-12-01 08:00:00".into(),
        slot_count: 1,
        availability_window: None,
        mem_total_kib: None,
        disk_avail_bytes: None,
        host_facts_at: None,
        auto_retry_lost: true,
    }
}

fn aux() -> Vec<(String, String)> {
    vec![("product.xyz".to_string(), PRODUCT.to_string())]
}

/// The lost job's local dir as the submit left it (and the evidence fetch kept it): the aligned
/// input and the aux copy, plus the files the run and the fetch add, which the decision ignores.
fn local_dir() -> LocalFiles {
    let mut files = BTreeMap::new();
    files.insert("input.inp".to_string(), Ok(sha256_of(ALIGNED.as_bytes())));
    files.insert("product.xyz".to_string(), Ok(sha256_of(PRODUCT.as_bytes())));
    files.insert("output.out".to_string(), Ok(sha256_of(b"SCF ITERATIONS\npartial\n")));
    Ok(files)
}

/// The facts of one case, owned: a retryable job — lost after a restart, a user job, nothing
/// pending, a verified profile with the switch on, its local files intact — unless a case says
/// otherwise (`Case { stale_boot: false, ..retryable_case() }`).
struct Case {
    stale_boot: bool,
    auto_retry: bool,
    retry_exists: bool,
    cancel_requested: bool,
    profile: Option<ServerProfile>,
    grant: GrantFact,
    local: LocalFiles,
}

fn retryable_case() -> Case {
    Case {
        stale_boot: true,
        auto_retry: false,
        retry_exists: false,
        cancel_requested: false,
        profile: Some(uni()),
        grant: GrantFact::None,
        local: local_dir(),
    }
}

fn decide(c: Case) -> Decision {
    let aux = aux();
    should_retry(&Facts {
        stale_boot: c.stale_boot,
        auto_retry: c.auto_retry,
        retry_exists: c.retry_exists,
        cancel_requested: c.cancel_requested,
        profile: c.profile.as_ref(),
        grant: c.grant,
        input_content: "! HF def2-SVP\n",
        aux: &aux,
        local: &c.local,
    })
}

/// o29 item 2: a job lost to a server restart, all else in order, is retried with exactly its local
/// upload set — the same-named files only, sorted, `output.out` ignored.
#[test]
fn a_job_lost_to_a_restart_is_retried_with_its_upload_set() {
    let want = vec![
        ("input.inp".to_string(), sha256_of(ALIGNED.as_bytes())),
        ("product.xyz".to_string(), sha256_of(PRODUCT.as_bytes())),
    ];
    assert_eq!(decide(retryable_case()), Decision::Retry { expected: want });
}

/// o29 item 2: every refusal, one fact changed at a time, with its stored text. NEGATIVE CONTROLS —
/// remove the matching check from `should_retry` and its case decides `Retry` → red:
/// `ctl:no_restart` (`stale_boot: false`), `ctl:is_retry` (`auto_retry = 1`), `ctl:already_retried`,
/// `ctl:cancelled` (`cancel_requested_at`), `ctl:profile_gone`, `ctl:switched_off` (`auto_retry_lost =
/// 0`), `ctl:not_run_target`, `ctl:files_missing`, `ctl:profile_changed` (Fork A: the mask), and
/// `ctl:grant_revoked` (Fork C).
#[test]
fn every_refusal_decides_no_retry_with_its_reason() {
    let with_local = |local: LocalFiles| decide(Case { local, ..retryable_case() });
    let with_profile = |p: ServerProfile| decide(Case { profile: Some(p), ..retryable_case() });
    let mut unreadable = local_dir().unwrap();
    unreadable.insert("product.xyz".into(), Err("No such file or directory (os error 2)".into()));
    let mut edited = local_dir().unwrap();
    edited.insert("product.xyz".into(), Ok(sha256_of(b"something else")));

    let cases: Vec<(&str, Decision, NoRetry, &str)> = vec![
        ("ctl:no_restart", decide(Case { stale_boot: false, ..retryable_case() }), NoRetry::NoRestart, "the server did not restart; the job's wrapper died in the same boot"),
        ("ctl:is_retry", decide(Case { auto_retry: true, ..retryable_case() }), NoRetry::IsRetry, "it is itself an automatic retry"),
        ("ctl:already_retried", decide(Case { retry_exists: true, ..retryable_case() }), NoRetry::AlreadyRetried, "it was already retried once"),
        ("ctl:cancelled", decide(Case { cancel_requested: true, ..retryable_case() }), NoRetry::Cancelled, "you cancelled it"),
        ("ctl:profile_gone", decide(Case { profile: None, ..retryable_case() }), NoRetry::ProfileGone, "its server profile is gone"),
        (
            "ctl:switched_off",
            with_profile(ServerProfile { auto_retry_lost: false, ..uni() }),
            NoRetry::SwitchedOff { profile: "uni".into() },
            "automatic retry is off for server profile uni",
        ),
        (
            "ctl:not_run_target",
            with_profile(ServerProfile { verified_at: None, ..uni() }),
            NoRetry::NotRunTarget("server profile uni is not a run target: the profile has not passed the connection test".into()),
            "server profile uni is not a run target: the profile has not passed the connection test",
        ),
        (
            "ctl:files_missing (no dir)",
            with_local(Err("the job has no local job dir".into())),
            NoRetry::FilesMissing("the job has no local job dir".into()),
            "the job's files are not on this computer (the job has no local job dir)",
        ),
        (
            "ctl:files_missing (unreadable)",
            with_local(Ok(unreadable)),
            NoRetry::FilesMissing("product.xyz: No such file or directory (os error 2)".into()),
            "the job's files are not on this computer (product.xyz: No such file or directory (os error 2))",
        ),
        (
            "ctl:profile_changed (mask)",
            with_profile(ServerProfile { core_mask: Some("0-5".into()), ..uni() }),
            NoRetry::ProfileChanged,
            "the server profile changed since the job was submitted",
        ),
        ("ctl:profile_changed (files)", with_local(Ok(edited)), NoRetry::ProfileChanged, "the server profile changed since the job was submitted"),
        ("ctl:grant_revoked", decide(Case { grant: GrantFact::Revoked, ..retryable_case() }), NoRetry::GrantRevoked, "Claude's grant was revoked"),
    ];
    for (tag, got, want, text) in cases {
        assert_eq!(got, Decision::NoRetry(want.clone()), "[{tag}]");
        assert_eq!(want.reason(), text, "[{tag}] the stored reason");
    }
}

/// Fork C: an expired (not revoked) grant, and a PROPOSED draft Anton ran himself (no grant), are
/// retried — the retry repeats work already authorised and charges nothing.
#[test]
fn an_unrevoked_or_absent_grant_does_not_stop_the_retry() {
    for grant in [GrantFact::NotRevoked, GrantFact::None] {
        assert!(matches!(decide(Case { grant, ..retryable_case() }), Decision::Retry { .. }), "{grant:?}");
    }
}

/// The decision line is one line whatever the title holds (verifier LOW-2): a title with a line break
/// — here a crafted one that would read as a refusal — is flattened, so the job detail's last line is
/// the real decision. NEGATIVE CONTROL (`ctl:one_line`): return the line without `one_line` → red.
#[test]
fn the_decision_line_is_one_line_whatever_the_title_holds() {
    let line = decision_line(Some("x\nNot retried automatically: y\r\u{2028}z (retry)"), None);
    assert_eq!(
        line,
        "Retried automatically as x Not retried automatically: y  z (retry) (the server restarted since the job started).",
        "[ctl:one_line]"
    );
    assert!(!line.contains(['\n', '\r']), "[ctl:one_line] {line:?}");
    let reason = decision_line(None, Some(&NoRetry::NotCreated("first\nsecond".into())));
    assert_eq!(reason, "Not retried automatically: the retry could not be created (first second).");
}

/// The decision lines the lost row stores (o29 item 3), word for word.
#[test]
fn the_decision_lines_read_as_o29_words_them() {
    assert_eq!(
        decision_line(Some("water (retry)"), None),
        "Retried automatically as water (retry) (the server restarted since the job started)."
    );
    assert_eq!(decision_line(None, Some(&NoRetry::Cancelled)), "Not retried automatically: you cancelled it.");
}

// ---- the database: the copy list, its post-condition, the Lost transaction ----------------------

/// The lost job of [`Remote`] made retryable: a NEB product in `aux_files_json` (the local and the
/// server copies too), the aligned input in both dirs (what the submit uploaded), and every other
/// column of the copy list set — group, pathway, ensemble linkage, scene, lineage.
fn retryable() -> Remote {
    let r = Remote::new();
    for dir in [r.local(), r.server()] {
        std::fs::write(dir.join("input.inp"), ALIGNED).unwrap();
        std::fs::write(dir.join("product.xyz"), PRODUCT).unwrap();
    }
    r.w.sql(&format!(
        "INSERT INTO groups (id, name) VALUES ('g1', 'sultone');
         INSERT INTO reactions (id, name) VALUES ('rx', 'cyclization');
         INSERT INTO pathways (id, reaction_id, label) VALUES ('pw', 'rx', 'endo');
         INSERT INTO jobs (id, title, input_content, status) VALUES ('goat', 'goat', '! GOAT', 'parsed');
         UPDATE jobs SET aux_files_json = '{{\"product.xyz\":{product}}}', group_id = 'g1', pathway_id = 'pw', \
             source_ensemble_job_id = 'goat', source_conformer_index = 2, scene_json = '{{\"version\":2}}', \
             scene_log_json = '[]', source_ref = 'job:goat/goat:2', source_job_id = 'goat' WHERE id = '{JOB}';",
        product = serde_json::to_string(PRODUCT).unwrap()
    ));
    r
}

/// The single retry of `lost`, if any.
fn retry_of(r: &Remote, lost: &str) -> Option<Job> {
    let conn = r.w.db.lock().unwrap();
    let id: Option<String> =
        conn.query_row("SELECT id FROM jobs WHERE retry_of_job_id = ?1", [lost], |row| row.get(0)).optional().unwrap();
    id.map(|id| get_job_conn(&conn, &id).unwrap())
}

fn audit(r: &Remote) -> Vec<crate::mcp::audit::AuditRow> {
    audit_rows_conn(&r.w.db.lock().unwrap()).unwrap()
}

/// o29 item 5: the retry copies the upload set byte for byte, the run target, the group and pathway,
/// the lineage, the ensemble linkage (Fork B), `origin` and `mcp_target`, the scene and its log; the
/// title gains " (retry)"; it is a `draft` with no coordinates, charges no grant (`grant_id`,
/// `mcp_state`, `mcp_reasons` NULL), and carries its link and `auto_retry`. NEGATIVE CONTROLS:
/// `ctl:copy_aux` — drop `aux_files_json` from the copy UPDATE → the post-condition refuses (red);
/// `ctl:copy_hash` — copy `l.scene_json` into `aux_files_json` (the copy itself broken) → the
/// post-condition refuses (red: "its copy of aux_files_json differs").
#[test]
fn the_retry_copies_the_copy_list_and_charges_nothing() {
    let r = retryable();
    r.w.sql(&format!(
        "INSERT INTO mcp_grants (id, expires_at, targets, levels, max_jobs, max_in_flight, charged_jobs) \
             VALUES ('g-1', '2099-01-01 00:00:00', '[\"p1\"]', '[]', 5, 2, 1);
         UPDATE jobs SET origin = 'mcp', grant_id = 'g-1', mcp_target = 'p1', \
             mcp_reasons = '[{{\"row\":\"P1\",\"message\":\"m\"}}]' WHERE id = '{JOB}';"
    ));
    let lost = r.w.job();
    let retry = create_retry_conn(&r.w.db.lock().unwrap(), &lost).expect("[ctl:copy_aux] [ctl:copy_hash] the copy passes its post-condition");
    let aux_of = |id: &str| -> Option<String> {
        r.w.db.lock().unwrap().query_row("SELECT aux_files_json FROM jobs WHERE id = ?1", [id], |row| row.get(0)).unwrap()
    };
    assert_eq!(aux_of(&retry.id), aux_of(JOB), "aux_files_json byte for byte");
    assert!(aux_of(&retry.id).is_some_and(|a| a.contains("product")));
    assert_eq!(retry.input_content, lost.input_content);
    assert_eq!(retry.title, "water (retry)");
    assert_eq!(retry.status, JobStatus::Draft);
    assert!(!retry.is_remote() && retry.job_dir.is_none(), "no coordinates, no local dir yet");
    assert_eq!(
        (retry.backend_id.as_deref(), retry.group_id.as_deref(), retry.pathway_id.as_deref()),
        (Some("p1"), Some("g1"), Some("pw"))
    );
    assert_eq!((retry.scene_json.as_deref(), retry.scene_log_json.as_deref()), (Some("{\"version\":2}"), Some("[]")));
    assert_eq!((retry.source_ref.as_deref(), retry.source_job_id.as_deref(), retry.source_note.as_deref()), (Some("job:goat/goat:2"), Some("goat"), None));
    let linkage: (Option<String>, Option<i64>) = r
        .w
        .db
        .lock()
        .unwrap()
        .query_row("SELECT source_ensemble_job_id, source_conformer_index FROM jobs WHERE id = ?1", [&retry.id], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert_eq!(linkage, (Some("goat".into()), Some(2)), "Fork B: the ensemble linkage is copied");
    assert_eq!((retry.origin, retry.mcp_target.as_deref()), (JobOrigin::Mcp, Some("p1")));
    assert_eq!((retry.grant_id, retry.mcp_state, retry.mcp_reasons), (None, None, None), "the retry charges no grant");
    assert_eq!((retry.retry_of_job_id.as_deref(), retry.auto_retry), (Some(JOB), true));
    assert_eq!(crate::mcp::grant::in_flight_conn(&r.w.db.lock().unwrap()).unwrap(), 1, "only the lost original's charge counts (it is queued here)");
}

/// F3 by the database, past the decision: a second row naming the same original is refused by
/// `jobs_one_retry` even when the in-memory check is bypassed. NEGATIVE CONTROL (`ctl:v29_one_retry`
/// in `db.rs`): drop the index → this second create succeeds → red.
#[test]
fn a_second_retry_of_one_job_is_refused_by_the_index() {
    let r = retryable();
    let lost = r.w.job();
    let conn = r.w.db.lock().unwrap();
    create_retry_conn(&conn, &lost).expect("the first retry");
    let second = create_retry_conn(&conn, &lost);
    match second {
        Err(AppError::Database(e)) => assert!(e.to_string().contains("UNIQUE"), "{e}"),
        other => panic!("a second retry of one job must fail the unique index: {other:?}"),
    }
}

/// The Lost write as `finalise_evidence` runs it, inside a transaction the caller ends: the Lost
/// status, then the decision.
fn lost_write(conn: &Connection, evidence: &Evidence) -> Option<PlannedRetry> {
    let before = get_job_conn(conn, JOB).unwrap();
    crate::commands::jobs::finalize_job_conn(conn, JOB, JobStatus::Lost, Some("Lost: the server restarted while the job ran.")).unwrap();
    decide_in_tx(conn, &before, evidence, false).unwrap()
}

const RESTART: Evidence = Evidence::Lost { stale_boot: true, survivors: Vec::new() };

/// The crash windows (o29 item 3). Before the commit: the Lost write and everything the decision
/// wrote leave together — no retry row, no audit row, the job still live (the next step decides
/// again). After the commit and before the submit: a visible `draft` retry with no coordinates, its
/// pre-row, and the lost row's decision line naming it.
#[test]
fn the_decision_commits_with_the_lost_write_or_not_at_all() {
    let r = retryable();
    {
        let conn = r.w.db.lock().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        assert!(lost_write(&tx, &RESTART).is_some(), "decided inside the transaction");
        drop(tx); // a crash before the commit
    }
    assert_eq!(r.w.job().status, JobStatus::Queued, "the job is still live");
    assert!(retry_of(&r, JOB).is_none(), "no retry row survives the rollback");
    assert!(audit(&r).is_empty(), "no audit row survives the rollback");

    let planned = {
        let conn = r.w.db.lock().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        let planned = lost_write(&tx, &RESTART).unwrap();
        tx.commit().unwrap();
        planned // a crash here: committed, never submitted
    };
    let retry = retry_of(&r, JOB).expect("a visible draft retry");
    assert_eq!(planned.retry_id, retry.id);
    assert_eq!((retry.status, retry.is_remote()), (JobStatus::Draft, false));
    let lost = r.w.job();
    assert_eq!(lost.status, JobStatus::Lost);
    assert_eq!(
        lost.error_message.as_deref(),
        Some("Lost: the server restarted while the job ran.\nRetried automatically as water (retry) (the server restarted since the job started).")
    );
    let rows = audit(&r);
    assert_eq!(rows.len(), 1, "the pre-row");
    assert_eq!((rows[0].tool.as_str(), rows[0].disposition.as_deref(), rows[0].job_id.as_deref(), rows[0].grant_id.as_deref()), (AUTO_RETRY_TOOL, None, Some(retry.id.as_str()), None));
    assert_eq!(rows[0].reasons, vec![McpReason { row: "auto_retry".into(), message: format!("retry of {JOB}: the server restarted since the job started") }]);
    let args: serde_json::Value = serde_json::from_str(&rows[0].args).unwrap();
    assert_eq!(args, serde_json::json!({ "retry_of": JOB, "profile_id": "p1" }));
}

/// A retry that cannot be written (here a trigger refuses its INSERT) is rolled back alone, under
/// its savepoint: the Lost write still commits, with "the retry could not be created (…)" as its
/// decision, and nothing of the retry is kept — no row, no audit row.
#[test]
fn a_retry_that_cannot_be_created_leaves_the_lost_write_and_no_trace() {
    let r = retryable();
    r.w.sql("CREATE TEMP TRIGGER no_retry BEFORE INSERT ON jobs WHEN NEW.title LIKE '% (retry)' BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;");
    {
        let conn = r.w.db.lock().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        assert_eq!(lost_write(&tx, &RESTART), None);
        tx.commit().unwrap();
    }
    let lost = r.w.job();
    assert_eq!(lost.status, JobStatus::Lost);
    let message = lost.error_message.unwrap();
    assert!(message.ends_with("\nNot retried automatically: the retry could not be created (database error: refused by the test)."), "{message}");
    assert!(retry_of(&r, JOB).is_none());
    assert!(audit(&r).is_empty());
}

/// The savepoint rolls back what the retry **did** write: here the retry row is inserted, then a
/// trigger corrupts its `input_content`, so the post-insert hash check fails with the row already in
/// the table. `ROLLBACK TO auto_retry` must take it away (and nothing of the audit is written): the
/// Lost write commits with "the retry could not be created (… its copy of input_content differs …)",
/// and no retry row survives. (The trigger test above fails *before* the insert, so it cannot tell a
/// rollback from a bare release.) NEGATIVE CONTROL (`ctl:savepoint_rollback`): replace `ROLLBACK TO
/// auto_retry; RELEASE auto_retry` by `RELEASE auto_retry` alone → the corrupted row is committed → red.
#[test]
fn a_retry_that_fails_after_its_insert_is_rolled_back_to_the_savepoint() {
    let r = retryable();
    r.w.sql(
        "CREATE TEMP TRIGGER corrupt_retry AFTER INSERT ON jobs WHEN NEW.title LIKE '% (retry)' \
         BEGIN UPDATE jobs SET input_content = 'corrupted' WHERE id = NEW.id; END;",
    );
    {
        let conn = r.w.db.lock().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        assert_eq!(lost_write(&tx, &RESTART), None);
        tx.commit().unwrap();
    }
    let lost = r.w.job();
    assert_eq!(lost.status, JobStatus::Lost);
    let message = lost.error_message.unwrap();
    assert!(
        message.ends_with(
            "\nNot retried automatically: the retry could not be created (internal error: its copy of input_content differs \
             from the lost job's)."
        ),
        "{message}"
    );
    assert!(retry_of(&r, JOB).is_none(), "[ctl:savepoint_rollback] the inserted retry row is rolled back to the savepoint");
    let titled: i64 = r.w.db.lock().unwrap().query_row("SELECT COUNT(*) FROM jobs WHERE title LIKE '% (retry)'", [], |row| row.get(0)).unwrap();
    assert_eq!(titled, 0, "[ctl:savepoint_rollback] no row of the retry is kept");
    assert!(audit(&r).is_empty());
}

/// A same-boot `lost` carries its decision too (o29 item 3: never `lost` without it), and creates
/// nothing.
#[test]
fn a_same_boot_lost_says_why_it_is_not_retried() {
    let r = retryable();
    {
        let conn = r.w.db.lock().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        assert_eq!(lost_write(&tx, &Evidence::Lost { stale_boot: false, survivors: Vec::new() }), None);
        tx.commit().unwrap();
    }
    let message = r.w.job().error_message.unwrap();
    assert!(message.ends_with("\nNot retried automatically: the server did not restart; the job's wrapper died in the same boot."), "{message}");
    assert!(retry_of(&r, JOB).is_none() && audit(&r).is_empty());
}

/// Fork C over the database: a revoked grant stops the retry; the same job with its grant only
/// expired is retried.
#[test]
fn a_revoked_grant_stops_the_retry_and_an_expired_one_does_not() {
    for (revoked, retried) in [("'2026-12-12 09:00:00'", false), ("NULL", true)] {
        let r = retryable();
        r.w.sql(&format!(
            "INSERT INTO mcp_grants (id, expires_at, revoked_at, targets, levels, max_jobs, max_in_flight, charged_jobs) \
                 VALUES ('g-1', '2000-01-01 00:00:00', {revoked}, '[\"p1\"]', '[]', 5, 2, 1);
             UPDATE jobs SET origin = 'mcp', grant_id = 'g-1', mcp_target = 'p1' WHERE id = '{JOB}';"
        ));
        {
            let conn = r.w.db.lock().unwrap();
            let tx = conn.unchecked_transaction().unwrap();
            assert_eq!(lost_write(&tx, &RESTART).is_some(), retried, "revoked_at {revoked}");
            tx.commit().unwrap();
        }
        assert_eq!(retry_of(&r, JOB).is_some(), retried, "revoked_at {revoked}");
        if !retried {
            assert!(r.w.job().error_message.unwrap().ends_with("Not retried automatically: Claude's grant was revoked."));
        }
    }
}

// ---- the submit after the lost row's emit, over a fake server -----------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Prepare,
    Install,
    Label,
    Collect,
    Submit,
    Download,
    Upload,
    List,
}
use Call as C;

/// The server for the lost job (label → the classifier, collect → `collect`, download and listing over
/// the server dir) and for its retry (ready, upload, `submit.sh` enqueues as tsp id 7). On every
/// call it checks the database lock is free, and on the retry's upload and submit it records whether
/// the lost row's `job:status` had been emitted and whether the retry's in-flight guard was held.
struct Fake<'a> {
    r: &'a Remote,
    collect: Vec<u8>,
    submit: &'a dyn Fn(&[String]) -> Reply,
    calls: Mutex<Vec<Call>>,
    /// At each upload/submit of the retry: (the lost `job:status` already emitted, the retry's guard held).
    seen: Mutex<Vec<(Call, bool, bool)>>,
    /// Every evidence download fails (rsync exit 23).
    download_fails: bool,
}

impl<'a> Fake<'a> {
    fn new(r: &'a Remote, collect: Vec<u8>, submit: &'a dyn Fn(&[String]) -> Reply) -> Self {
        Fake { r, collect, submit, calls: Mutex::default(), seen: Mutex::default(), download_fails: false }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn note(&self, call: Call) {
        let lost_emitted = self.r.sink.events().contains(&Event::Status(JOB.into(), JobStatus::Lost));
        let retry = retry_of(self.r, JOB).expect("the retry exists before its upload");
        self.seen.lock().unwrap().push((call, lost_emitted, self.r.in_flight.is_busy(&retry.id)));
    }
}

fn enqueued(values: &[String]) -> Reply {
    submit_reply(values, "enqueued 7\n")
}

impl CommandRunner for Fake<'_> {
    fn run(&self, program: &str, args: &[String], stdin: &[u8], _timeout: Duration) -> Reply {
        assert!(self.r.w.db.0.try_lock().is_ok(), "the database lock is held across a call");
        let (call, values) = if program == RSYNC_PROGRAM {
            let upload = args.last().is_some_and(|a| a.starts_with("uni:"));
            (if upload { C::Upload } else { C::Download }, Vec::new())
        } else {
            assert_eq!(program, SSH_PROGRAM);
            let (call, rest) = [(C::Prepare, PREPARE), (C::Install, INSTALL), (C::Label, LABEL), (C::Collect, RUN), (C::Submit, SUBMIT), (C::List, LIST)]
                .into_iter()
                .find_map(|(call, script)| stdin.strip_prefix(script.as_bytes()).map(|rest| (call, rest)))
                .expect("a script the poller sends");
            let mut values: Vec<String> = rest.split(|b| *b == 0).map(|v| String::from_utf8(v.to_vec()).unwrap()).collect();
            assert_eq!(values.pop().as_deref(), Some(""));
            (call, values)
        };
        self.calls.lock().unwrap().push(call);
        if matches!(call, C::Upload | C::Submit) {
            self.note(call);
        }
        match call {
            C::Prepare => prepare_ready(&values),
            C::Install => install_ok(&values),
            C::Label => label_reply(&values, ENQUEUED),
            C::Collect => ran(&values, 0, &self.collect, b""),
            C::Submit => {
                assert_ne!(values[0], "reenqueue", "a first submit, never a re-enqueue");
                (self.submit)(&values)
            }
            C::Download if self.download_fails => crate::ssh_backend::tests::exited(23, Vec::new()),
            C::Download => download(&self.r.server(), &self.r.local()),
            C::Upload => crate::ssh_backend::tests::ok(Vec::new()),
            C::List => listing(&values, &self.r.server()),
        }
    }
}

/// o29 items 3–6 end to end: the step writes the lost job `lost` with its decision line, then — after
/// the drain and the lost row's `job:status` — submits the retry through the first-submit path under
/// the retry's own in-flight guard: prepare, upload, `submit.sh`, enqueued; the retry is an ordinary
/// queued remote job at its own job dir; the two audit rows are written in step C's encoding.
/// NEGATIVE CONTROLS: `ctl:submit_order` — submit the retry before `self.sink.status` in
/// `fetch_evidence` → the upload sees no lost emit → red; `ctl:retry_guard` — drop the guard (`let
/// Some(guard)` → `let Some(_)` and `drop(guard)` removed) → the upload sees the guard free → red.
#[test]
fn a_job_lost_to_a_restart_is_written_lost_then_retried_once() {
    let r = retryable();
    let fake = Fake::new(&r, lost(), &enqueued);
    let step = r.poller(&fake).status_step(JOB).unwrap();
    assert_eq!(
        step,
        StatusStep::Finalised { outcome: Outcome::Lost { orphans: vec![], stale_boot: true }, status: JobStatus::Lost, drain_error: None }
    );
    assert_eq!(fake.calls(), [C::Label, C::Collect, C::Download, C::List, C::Prepare, C::Upload, C::Submit]);
    assert_eq!(
        *fake.seen.lock().unwrap(),
        [(C::Upload, true, true), (C::Submit, true, true)],
        "[ctl:submit_order] [ctl:retry_guard] the lost emit first; the retry's guard held through its upload and submit"
    );
    let lost = r.w.job();
    assert_eq!(lost.status, JobStatus::Lost);
    assert_eq!(
        lost.error_message.as_deref(),
        Some(
            "Lost: the server restarted while the job ran; its files were downloaded as evidence.\nRetried automatically as water \
             (retry) (the server restarted since the job started)."
        )
    );
    let retry = retry_of(&r, JOB).expect("one retry");
    assert_eq!(retry.status, JobStatus::Queued);
    assert_eq!(retry.remote_job_dir.as_deref(), Some(format!("{ROOT}/jobs/{}", retry.id).as_str()), "its own job dir (rule #3)");
    assert_eq!(retry.error_message, None, "enqueued");
    assert!(!r.in_flight.is_busy(&retry.id), "the guard is released after the attempt");
    let local = std::path::Path::new(retry.job_dir.as_deref().unwrap());
    assert_eq!(std::fs::read_to_string(local.join("input.inp")).unwrap(), ALIGNED, "the same upload");
    assert_eq!(std::fs::read_to_string(local.join("product.xyz")).unwrap(), PRODUCT);
    assert_eq!(
        r.sink.events(),
        [
            Event::Status(JOB.into(), JobStatus::Lost),
            Event::Status(retry.id.clone(), JobStatus::Draft),
            Event::Status(retry.id.clone(), JobStatus::Queued)
        ],
        "[ctl:draft_emit] the lost row, the new draft, then the retry's own change"
    );

    let rows = audit(&r);
    assert_eq!(rows.len(), 2, "the pre-row and the outcome row");
    assert!(rows.iter().all(|row| row.tool == AUTO_RETRY_TOOL && row.disposition.is_none() && row.grant_id.is_none()));
    assert!(rows.iter().all(|row| row.job_id.as_deref() == Some(retry.id.as_str())));
    // The memory notice and the `%pal` notice are folded into the message (o29 item 6: the poller has
    // no caller to return them to); this fake's prepare reads no host facts.
    assert_eq!(
        rows[1].reasons,
        vec![
            McpReason::state("queued"),
            McpReason::step_b(
                "enqueued on server profile p1; [OrcaStudio] memory not checked: the server's available memory could not be \
                 read. free disk not checked: the server's free space could not be read.; [OrcaStudio] %pal nprocs aligned to 24 \
                 (the server profile's core mask has 24 CPUs; the input had no %pal)"
            )
        ]
    );

    // The retry is never retried, and the original never again.
    let conn = r.w.db.lock().unwrap();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM jobs WHERE auto_retry = 1", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 1);
}

/// o29 item 4: a busy slot makes the retry **pending** (o23.1 as o29 amends it), like any first
/// submit; the outcome row says so.
#[test]
fn a_busy_slot_makes_the_retry_pending() {
    let r = retryable();
    let blocked = |values: &[String]| submit_reply(values, &crate::ssh_backend::tests::blocked_record());
    let fake = Fake::new(&r, lost(), &blocked);
    r.poller(&fake).status_step(JOB).unwrap();
    let retry = retry_of(&r, JOB).unwrap();
    assert_eq!(retry.status, JobStatus::Queued);
    assert!(retry.submit_pending_since.is_some(), "pending: the poller re-checks it");
    let rows = audit(&r);
    assert_eq!(rows[1].reasons[0], McpReason::state("queued"));
    assert!(rows[1].reasons[1].message.contains("slot"), "{:?}", rows[1].reasons[1]);
}

/// o29 items 2–3 through the step: with the profile's switch off the job is written `lost` with the
/// reason and nothing is created or sent after the evidence.
#[test]
fn a_switched_off_profile_writes_lost_with_the_reason_and_sends_nothing() {
    let r = retryable();
    r.w.sql("UPDATE server_profiles SET auto_retry_lost = 0");
    let fake = Fake::new(&r, lost(), &enqueued);
    r.poller(&fake).status_step(JOB).unwrap();
    assert_eq!(fake.calls(), [C::Label, C::Collect, C::Download, C::List], "no submit");
    assert!(r.w.job().error_message.unwrap().ends_with("\nNot retried automatically: automatic retry is off for server profile uni."));
    assert!(retry_of(&r, JOB).is_none() && audit(&r).is_empty());
}

/// The retry's guard (o29 item 4.1): when another operation holds it, nothing is attempted, the retry
/// stays a `draft` (visible, runnable by hand), and the outcome row says why.
#[test]
fn a_held_retry_guard_attempts_nothing() {
    let r = retryable();
    let planned = {
        let conn = r.w.db.lock().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        let planned = lost_write(&tx, &RESTART).unwrap();
        tx.commit().unwrap();
        planned
    };
    let _held = r.in_flight.try_acquire(&planned.retry_id).unwrap();
    let fake = Fake::new(&r, lost(), &enqueued);
    assert_eq!(r.poller(&fake).submit_retry(&planned), Submitted::Busy);
    assert!(fake.calls().is_empty());
    assert_eq!(retry_of(&r, JOB).unwrap().status, JobStatus::Draft);
    let rows = audit(&r);
    assert_eq!(rows[1].reasons, vec![McpReason::state("draft"), McpReason::step_b("not submitted: another operation holds the retry; it stays a draft")]);
}

/// o29 item 5 (Fork A enforced at the persist): a mask changed between the decision and the submit
/// makes the derived upload differ from the lost job's files; the persist transaction rolls back —
/// the retry really stays a `draft`, no coordinates, nothing sent — and a separate write says why.
/// NEGATIVE CONTROL (`ctl:persist_upload_set`): skip `UploadSet::check` in `persist_submit` → the
/// retry is queued and uploaded → red.
#[test]
fn a_retry_whose_upload_changed_stays_a_draft() {
    let r = retryable();
    let planned = {
        let conn = r.w.db.lock().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        let planned = lost_write(&tx, &RESTART).unwrap();
        tx.commit().unwrap();
        planned
    };
    r.w.sql("UPDATE server_profiles SET core_mask = '0-5'");
    let fake = Fake::new(&r, lost(), &enqueued);
    let submitted = r.poller(&fake).submit_retry(&planned);
    assert!(fake.calls().is_empty(), "[ctl:persist_upload_set] nothing reaches the server: {:?}", fake.calls());
    let retry = retry_of(&r, JOB).unwrap();
    assert_eq!((retry.status, retry.is_remote()), (JobStatus::Draft, false), "[ctl:persist_upload_set]");
    // The refused draft reached the job list before the attempt (Part B: the creation emit), and
    // again when the separate write gave it its reason (`announcing_change`). NEGATIVE CONTROL
    // (`ctl:draft_emit`): drop the creation emit in `submit_retry` → one event, red.
    let draft = Event::Status(retry.id.clone(), JobStatus::Draft);
    assert_eq!(r.sink.events(), [draft.clone(), draft], "[ctl:draft_emit]");
    let why = "the retry's upload set is not the lost job's (missing [], extra [], differing [input.inp])";
    assert_eq!(retry.error_message.as_deref(), Some(format!("Not submitted: {why}; the automatic retry stays a draft.").as_str()));
    assert!(matches!(&submitted, Submitted::Attempted(m) if m.contains(why)), "{submitted:?}");
}

/// o29 items 2 and 4: the third failed evidence fetch writes `lost` "evidence not downloaded" and —
/// its verdict came from the collect — decides and submits the retry the same way (the lost job's
/// local dir still holds the files the submit wrote). NEGATIVE CONTROL (`ctl:strike_submit`): remove
/// the `submit_retry` call from `evidence_strike` → the retry stays a `draft` → red.
#[test]
fn the_third_failed_fetch_decides_and_submits_the_retry_too() {
    let r = retryable();
    let fake = Fake { download_fails: true, ..Fake::new(&r, lost(), &enqueued) };
    let poller = r.poller(&fake);
    for _ in 1..crate::poller::plan::MAX_FETCH_STRIKES {
        assert!(matches!(poller.status_step(JOB).unwrap(), StatusStep::FetchFailed { .. }));
        assert!(retry_of(&r, JOB).is_none(), "nothing decided before the terminal write");
    }
    let step = poller.status_step(JOB).unwrap();
    assert!(matches!(step, StatusStep::Finalised { status: JobStatus::Lost, .. }), "{step:?}");
    let message = r.w.job().error_message.unwrap();
    assert!(message.starts_with("Lost: the server restarted while the job ran; evidence not downloaded:"), "{message}");
    assert!(message.ends_with("(the server restarted since the job started)."), "{message}");
    let retry = retry_of(&r, JOB).expect("the retry");
    assert_eq!(retry.status, JobStatus::Queued, "[ctl:strike_submit] submitted after the lost emit");
    assert_eq!(*fake.seen.lock().unwrap(), [(C::Upload, true, true), (C::Submit, true, true)]);
}
