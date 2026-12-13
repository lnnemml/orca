//! The M3b tools over the wire (ADR-027 decisions 5, 7 and 8; M0 amendment, items 5 and 6; M3b Part
//! B): `cancel_job`, `create_group` and `wait_for_jobs` registered in the `rmcp` service, served on
//! `tauri::async_runtime` over the real socket and called by a raw NDJSON client, so every assertion
//! is on what the model would receive. `cancel_job` runs in a scratch [`CancelWorld`]: a real
//! `Poller` over the served database and a recording dispatch (the app's world, `AppCancelWorld`,
//! needs an `AppHandle`; its body is pinned in `wiring_tests`). Each control in the session's
//! `m3b_partb_controls.py` names the test it turns red by its tag.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;

use serde_json::{json, Value};

use super::create_job_task::WriteSeams;
use super::lifecycle::{Hooks, LifecycleEnv, McpLifecycle};
use super::listener::{kernel_peer_uid, own_uid};
use super::m3b_tools::{
    announce_groups_changed, CancelCall, CancelWorld, CANCEL_JOB_DESCRIPTION, CREATE_GROUP_DESCRIPTION, WAIT_FOR_JOBS_DESCRIPTION,
};
use super::service::{ConnState, HostPaths, INSTRUCTIONS, RECOVERY_SENTENCE};
use super::test_support::{eventually, where_am_i, Client, NoStepB, Ran, RecordingDb, Scratch};
use super::CONNECTIONS;
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::execution_backend::FetchPolicy;
use crate::in_flight::InFlight;
use crate::mcp::audit::audit_rows_conn;
use crate::mcp::cancel::{CancelJobResult, SUBMITTING_REFUSED};
use crate::mcp::create_job::StatusEmit;
use crate::mcp::create_job_test_support::NoSidecar;
use crate::mcp::steps::reconcile_submitting_conn;
use crate::mcp::test_db::{grant, TestDb};
use crate::mcp::tools::wait::{JOB_ID_MAX_BYTES, KNOWN_MAX};
use crate::mcp::tools::{ToolError, RESULT_CAP_BYTES};
use crate::models::job::{Job, JobStatus};
use crate::poller::live_log::LiveLog;
use crate::poller::plan::PollerMemory;
use crate::poller::remote_state::RemoteStates;
use crate::poller::{Poller, RecordingSink, SystemClock};
use crate::remote::ssh::{CommandRunner, ProcessOutput, TransportError};

const SOON: Duration = Duration::from_secs(10);

/// The three M3b tools.
const M3B_TOOLS: [&str; 3] = ["cancel_job", "create_group", "wait_for_jobs"];

/// No ssh or rsync here: every job is local.
struct NoSsh;

impl CommandRunner for NoSsh {
    fn run(&self, program: &str, _: &[String], _: &[u8], _: Duration) -> Result<ProcessOutput, TransportError> {
        panic!("no {program} call in the M3b tool tests");
    }
}

/// `cancel_job`'s world over the served database: a real `Poller` and a dispatch that records the job
/// and marks it `cancelled`, as a local backend's cancel of a queued job does.
struct ScratchCancel {
    db: Arc<DbState>,
    in_flight: InFlight,
    memory: PollerMemory,
    live: LiveLog,
    remote: RemoteStates,
    sink: RecordingSink,
    data_dir: PathBuf,
    dispatched: Mutex<Vec<String>>,
    /// Where each `run` ran: the tool must call it on the blocking pool (the cancel core takes
    /// `DbState`, a sync mutex, and may make ssh calls).
    ran: Mutex<Vec<Ran>>,
}

impl CancelWorld for ScratchCancel {
    fn run(&self, call: CancelCall<'_>) -> Result<CancelJobResult, ToolError> {
        self.ran.lock().unwrap().push(where_am_i());
        let poller = Poller {
            db: &self.db,
            runner: &NoSsh,
            in_flight: &self.in_flight,
            memory: &self.memory,
            live: &self.live,
            remote: &self.remote,
            sink: &self.sink,
            policy: FetchPolicy::SMALL_ONLY,
            data_dir: &self.data_dir,
            clock: &SystemClock,
        };
        call(&poller, &|job: Job| -> Result<(), AppError> {
            self.dispatched.lock().unwrap().push(job.id.clone());
            let conn = self.db.0.try_lock().map_err(|_| AppError::Internal("DbState held during the dispatch".into()))?;
            conn.execute("UPDATE jobs SET status = 'cancelled' WHERE id = ?1", [&job.id])?;
            Ok(())
        })
    }
}

/// What the database looked like at the moment of one `groups:changed` emit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GroupsSeen {
    /// `DbState` could be locked from inside the emit: the tool had released it.
    pub(super) lock_free: bool,
    /// `groups` rows another connection sees: committed ones only (-1: the read failed).
    pub(super) groups_committed: i64,
    /// `mcp_audit` rows of `create_group` another connection sees.
    pub(super) audit_committed: i64,
    /// Every `mcp_audit` row another connection sees (the organization writes' rows included).
    pub(super) all_audit_committed: i64,
}

/// The emit seam of the served app: records every `groups:changed` with [`GroupsSeen`], taken inside
/// the call. The observer is its own connection, so an uncommitted insert is invisible to it.
pub(super) struct GroupsRecorder {
    state: Arc<DbState>,
    observer: Mutex<Connection>,
    seen: Mutex<Vec<GroupsSeen>>,
    job_status: Mutex<Vec<String>>,
}

impl GroupsRecorder {
    fn new(state: Arc<DbState>, observer: Connection) -> Self {
        Self { state, observer: Mutex::new(observer), seen: Mutex::new(Vec::new()), job_status: Mutex::new(Vec::new()) }
    }

    pub(super) fn seen(&self) -> Vec<GroupsSeen> {
        self.seen.lock().unwrap().clone()
    }
}

impl StatusEmit for GroupsRecorder {
    fn job_status(&self, job_id: &str, _: JobStatus) {
        self.job_status.lock().unwrap().push(job_id.to_string());
    }

    fn groups_changed(&self) {
        let lock_free = self.state.0.try_lock().is_ok();
        let observer = self.observer.lock().unwrap();
        let count = |sql: &str| observer.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(-1);
        self.seen.lock().unwrap().push(GroupsSeen {
            lock_free,
            groups_committed: count("SELECT COUNT(*) FROM groups"),
            audit_committed: count("SELECT COUNT(*) FROM mcp_audit WHERE tool = 'create_group'"),
            all_audit_committed: count("SELECT COUNT(*) FROM mcp_audit"),
        });
    }
}

pub(super) struct Served {
    pub(super) db: TestDb,
    pub(super) groups: Arc<GroupsRecorder>,
    cancel: Arc<ScratchCancel>,
    /// The service's `DbSource`, recording where each touch ran.
    pub(super) recording: Arc<RecordingDb>,
    pub(super) scratch: Scratch,
    lc: Arc<McpLifecycle>,
}

/// A served app over a scratch database with a grant, Claude's queued job `m1`, Anton's queued job
/// `u1`, a running job `r1`, `seed`'s rows, and (after the switch-on) Claude's charged draft in step
/// B `d2`.
pub(super) fn served(tag: &str, seed: impl FnOnce(&TestDb)) -> Served {
    let db = TestDb::new(tag);
    let g = grant(&db.conn, 5, 2).id;
    db.job("m1", "queued", Some(&g));
    db.job("u1", "queued", None);
    db.job("r1", "running", None);
    seed(&db);
    let state = Arc::new(DbState(Mutex::new(db.open_another())));
    let recording = RecordingDb::new(state.clone());
    let cancel = Arc::new(ScratchCancel {
        db: state.clone(),
        in_flight: InFlight::default(),
        memory: PollerMemory::new(),
        live: LiveLog::new(),
        remote: RemoteStates::new(),
        sink: RecordingSink::default(),
        data_dir: db.dir.clone(),
        dispatched: Mutex::new(Vec::new()),
        ran: Mutex::new(Vec::new()),
    });
    let groups = Arc::new(GroupsRecorder::new(state.clone(), db.open_another()));
    let scratch = Scratch::new(tag);
    let env = LifecycleEnv {
        paths: Ok(scratch.paths()),
        db: recording.clone(),
        host: Arc::new(HostPaths { meminfo: db.dir.join("meminfo"), data_dir: db.dir.clone() }),
        reconcile: Box::new(reconcile_submitting_conn),
        peer_uid: kernel_peer_uid(),
        own_uid: own_uid(),
        hooks: Hooks::default(),
        write_seams: WriteSeams {
            smiles: Arc::new(NoSidecar),
            step_b: Arc::new(NoStepB),
            emit: groups.clone(),
            cancel: cancel.clone(),
        },
    };
    let lc = McpLifecycle::new(env);
    let status = lc.set_enabled(true).unwrap();
    assert!(status.serving, "{status:?}");
    // Created after the switch-on's reconciliation, which would refund it: a charged draft in step B
    // exists only while a `create_job` task runs.
    db.job("d2", "draft", Some(&g));
    db.conn.execute("UPDATE jobs SET mcp_state = 'submitting' WHERE id = 'd2'", []).unwrap();
    db.conn.execute("UPDATE mcp_grants SET charged_jobs = 1 WHERE id = ?1", [&g]).unwrap();
    recording.take();
    Served { db, groups, cancel, recording, scratch, lc }
}

impl Served {
    pub(super) fn client(&self) -> Client {
        let mut c = Client::connect(&self.scratch.paths().socket);
        c.initialize(1);
        c
    }

    fn status(&self, id: &str) -> String {
        self.db.conn.query_row("SELECT status FROM jobs WHERE id = ?1", [id], |r| r.get(0)).unwrap()
    }

    fn dispatched(&self) -> Vec<String> {
        self.cancel.dispatched.lock().unwrap().clone()
    }

    fn live_connection(&self) -> Arc<ConnState> {
        let live = || self.lc.connections().into_iter().filter(|c| !c.is_closed()).collect::<Vec<_>>();
        assert!(eventually(SOON, || live().len() == 1));
        live().remove(0)
    }
}

/// A project Anton made by hand (`parent_id IS NULL`): `create_group` only nests under one.
fn project(db: &TestDb) {
    db.conn.execute("INSERT INTO groups (id, name, created_at) VALUES ('p', 'study', '2000-01-01 00:00:00')", []).unwrap();
}

pub(super) fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

pub(super) fn tools(c: &mut Client) -> Vec<Value> {
    c.request(2, "tools/list", json!({}));
    c.response(2).unwrap()["result"]["tools"].as_array().unwrap().clone()
}

// ----- registration -----

/// The three tools are listed; each description carries the recovery sentence and says what the brief
/// requires (`wait_for_jobs`: a mistyped id is answered at once as "gone", `timeout_s` capped at 600,
/// the 2 s tick); each schema refuses unknown properties and carries the core's bounds. Tags
/// `REGISTERED-M3B`, `RECOVERY-M3B`.
#[test]
fn the_m3b_tools_are_listed_with_their_descriptions_and_schemas() {
    let s = served("m3b-list", |_| {});
    let mut c = s.client();
    let tools = tools(&mut c);
    let tool = |name: &str| tools.iter().find(|t| t["name"] == name).cloned();
    for name in M3B_TOOLS {
        let t = tool(name);
        assert!(t.is_some(), "REGISTERED-M3B: {name} is not listed");
        let t = t.unwrap();
        let description = t["description"].as_str().unwrap();
        assert!(description.contains(RECOVERY_SENTENCE), "RECOVERY-M3B: {name}'s description lacks the recovery sentence");
        assert!(description.len() <= 700, "{name}: {} bytes", description.len());
        assert_eq!(t["inputSchema"]["additionalProperties"], json!(false), "{name}: {}", t["inputSchema"]);
    }
    assert_eq!(tool("cancel_job").unwrap()["description"], CANCEL_JOB_DESCRIPTION);
    assert_eq!(tool("create_group").unwrap()["description"], CREATE_GROUP_DESCRIPTION);
    let wait = WAIT_FOR_JOBS_DESCRIPTION;
    // ADR-027 B13 amendment, item 8: the measured lengths with the 55-byte recovery sentence.
    assert_eq!((wait.len(), CANCEL_JOB_DESCRIPTION.len()), (527, 521), "the measured description lengths");
    assert_eq!(tool("wait_for_jobs").unwrap()["description"], wait);
    for says in ["answered at once as \"gone\"", "a mistyped one included", "capped at 600", "every 2 s", "answers at once"] {
        assert!(wait.contains(says), "wait_for_jobs' description says `{says}`: {wait}");
    }
    for says in ["origin mcp", "A job Anton made is refused", "audit log"] {
        assert!(CANCEL_JOB_DESCRIPTION.contains(says), "cancel_job's description says `{says}`");
    }

    let prop = |tool_name: &str, p: &str| tool(tool_name).unwrap()["inputSchema"]["properties"][p].clone();
    assert_eq!(prop("cancel_job", "job_id")["maxLength"], json!(64));
    assert_eq!(prop("create_group", "name")["maxLength"], json!(200));
    assert_eq!(prop("create_group", "parent_id")["maxLength"], json!(64));
    let required = tool("create_group").unwrap()["inputSchema"]["required"].clone();
    assert!(required.as_array().is_some_and(|r| r.contains(&json!("parent_id"))), "B7 item 3: parent_id is required: {required}");
    assert_eq!((prop("wait_for_jobs", "known")["minProperties"].clone(), prop("wait_for_jobs", "known")["maxProperties"].clone()), (json!(1), json!(50)));
    assert!(prop("wait_for_jobs", "timeout_s").get("maximum").is_none(), "a larger timeout is capped, not refused");
    let known = prop("wait_for_jobs", "known");
    assert_eq!(
        (known["propertyNames"]["minLength"].clone(), known["propertyNames"]["maxLength"].clone()),
        (json!(1), json!(64)),
        "SCHEMA-KNOWN: each id's bounds: {known}"
    );
    let statuses: Vec<&str> = JobStatus::ALL.iter().map(|s| s.as_str()).collect();
    assert_eq!(known["additionalProperties"]["enum"], json!(statuses), "SCHEMA-KNOWN: the values are the job statuses: {known}");
}

/// The server's instructions (the `initialize` result) name the M3b tools (the verifier's INFO-4).
#[test]
fn the_instructions_name_the_m3b_tools() {
    let s = served("m3b-instr", |_| {});
    let mut c = Client::connect(&s.scratch.paths().socket);
    let init = c.initialize(1);
    assert_eq!(init["instructions"], INSTRUCTIONS);
    for name in M3B_TOOLS {
        assert!(INSTRUCTIONS.contains(name), "the instructions name {name}: {INSTRUCTIONS}");
    }
}

/// Every M3b tool's answer reaches the client as `respond` writes it: compact JSON (see the read
/// tools' `every_tool_answers_through_respond`, which pins the fourteen read tools). Tag `RESPOND-M3B`.
#[test]
fn every_m3b_tool_answers_through_respond() {
    let s = served("m3b-respond", project);
    let mut c = s.client();
    let calls = [
        ("cancel_job", json!({ "job_id": "m1" })),
        ("create_group", json!({ "name": "SN2 study", "parent_id": "p" })),
        ("wait_for_jobs", json!({ "known": { "m1": "running" }, "timeout_s": 0 })),
    ];
    for (i, (name, args)) in calls.into_iter().enumerate() {
        let (text, is_error) = c.call_and_wait(10 + i as u64, name, args);
        assert!(!is_error, "{name}: {text}");
        let compact = serde_json::to_string(&json_of(&text)).unwrap();
        assert_eq!(text.len(), compact.len(), "RESPOND-M3B: {name} is not served as compact JSON: {}", &text[..text.len().min(120)]);
    }
}

// ----- cancel_job -----

/// Over the wire: Anton's job is refused and never dispatched; a draft in step B is refused with its
/// own reason; Claude's queued job is dispatched once, with its pre-row and outcome row. Tag
/// `ORIGIN-E2E`.
#[test]
fn cancel_job_refuses_antons_job_end_to_end_and_cancels_claudes() {
    let s = served("m3b-cancel", |_| {});
    let mut c = s.client();

    let (text, is_error) = c.call_and_wait(10, "cancel_job", json!({ "job_id": "u1" }));
    assert!(!is_error, "{text}");
    let refused = json_of(&text);
    assert_eq!(refused["outcome"], "refused", "ORIGIN-E2E: {text}");
    assert_eq!(s.dispatched(), Vec::<String>::new(), "ORIGIN-E2E: Anton's job was dispatched");
    assert_eq!(s.status("u1"), "queued", "ORIGIN-E2E: Anton's job was touched");

    let (text, _) = c.call_and_wait(11, "cancel_job", json!({ "job_id": "d2" }));
    let submitting = json_of(&text);
    assert_eq!((submitting["outcome"].clone(), submitting["reasons"][0]["message"].clone()), (json!("refused"), json!(SUBMITTING_REFUSED)));

    let (text, is_error) = c.call_and_wait(12, "cancel_job", json!({ "job_id": "m1" }));
    assert!(!is_error, "{text}");
    let done = json_of(&text);
    assert_eq!((done["outcome"].clone(), done["result"].clone(), done["status_before"].clone()), (json!("requested"), json!("dispatched"), json!("queued")));
    assert_eq!(s.dispatched(), vec!["m1".to_string()]);
    assert_eq!(s.status("m1"), "cancelled");

    let (text, is_error) = c.call_and_wait(13, "cancel_job", json!({ "job_id": "nope" }));
    assert!(is_error && text.contains("does not exist"), "{text}");

    let rows = audit_rows_conn(&s.db.conn).unwrap();
    let kinds: Vec<(Option<&str>, &str)> = rows.iter().map(|r| (r.disposition.as_deref(), r.reasons[0].row.as_str())).collect();
    assert_eq!(kinds, [(Some("refused"), "origin"), (Some("refused"), "submitting"), (None, "cancel"), (None, "cancel")]);
}

// ----- create_group -----

/// Over the wire: a group is created trimmed with its audit row; an unknown parent and a blank name
/// are tool errors with no row.
#[test]
fn create_group_creates_a_group_with_its_row() {
    let s = served("m3b-group", project);
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(10, "create_group", json!({ "name": "  TS search  ", "parent_id": "p" }));
    assert!(!is_error, "{text}");
    let group = json_of(&text);
    assert_eq!(group["name"], "TS search");
    let (text, is_error) = c.call_and_wait(11, "create_group", json!({ "name": "child", "parent_id": group["group_id"] }));
    assert!(!is_error, "{text}");
    assert_eq!(json_of(&text)["parent_id"], group["group_id"]);
    let (text, is_error) = c.call_and_wait(12, "create_group", json!({ "name": "x", "parent_id": "no-such" }));
    assert!(is_error && text.contains("does not exist"), "{text}");
    let (text, is_error) = c.call_and_wait(13, "create_group", json!({ "name": "   ", "parent_id": "p" }));
    assert!(is_error && text.contains("empty"), "{text}");
    let rows = audit_rows_conn(&s.db.conn).unwrap();
    assert_eq!(rows.iter().map(|r| r.tool.as_str()).collect::<Vec<_>>(), ["create_group", "create_group"]);
}

/// B7 amendment, items 3 and 14: `create_group` without `parent_id` is serde's missing-field error
/// from the `Parameters` layer — before anything is read: no group (above all, no new project), no
/// audit row, no emit — and an empty one is refused with item 3's message. NEGATIVE CONTROL
/// (`ctl:parent_required`): make `parent_id` optional again (`Option<String>` in the tool and the
/// core args, `parent_id.as_deref()` into the core) → no missing-field error → red.
#[test]
fn create_group_without_a_parent_is_refused_before_anything_is_read() {
    let s = served("m3b-group-required", project);
    let mut c = s.client();
    s.recording.take();
    let (text, is_error) = c.call_and_wait(10, "create_group", json!({ "name": "a new project" }));
    assert!(is_error && text.contains("missing field `parent_id`"), "[ctl:parent_required] {text}");
    assert!(s.recording.take().is_empty(), "[ctl:parent_required] the database was touched");
    let (text, is_error) = c.call_and_wait(11, "create_group", json!({ "name": "a new project", "parent_id": null }));
    assert!(is_error && text.contains("invalid type: null"), "an explicit null is refused too: {text}");
    let (text, is_error) = c.call_and_wait(12, "create_group", json!({ "name": "x", "parent_id": "" }));
    assert!(is_error && text.contains("projects (top-level groups) are Anton's"), "{text}");

    let roots: i64 = s.db.conn.query_row("SELECT COUNT(*) FROM groups WHERE parent_id IS NULL", [], |r| r.get(0)).unwrap();
    let groups: i64 = s.db.conn.query_row("SELECT COUNT(*) FROM groups", [], |r| r.get(0)).unwrap();
    assert_eq!((roots, groups), (1, 1), "[ctl:parent_required] no group, no project was created");
    assert!(audit_rows_conn(&s.db.conn).unwrap().is_empty(), "[ctl:parent_required] an argument error has no row");
    assert_eq!(s.groups.seen(), vec![], "[ctl:parent_required] nothing is announced");
}

/// `groups:changed` (M4 amendment, item 7): a created group is announced once, after its transaction
/// committed and with `DbState` released (the recorder reads both from inside the emit, through a
/// second connection). Tags `GROUPS-EMIT` (the tool not emitting), `GROUPS-AFTER-COMMIT` (the emit
/// before the call), `GROUPS-LOCK-FREE` (the emit while `DbState` is held).
#[test]
fn create_group_announces_a_created_group_after_the_commit_and_the_lock() {
    let s = served("m3b-groups-emit", project);
    let mut c = s.client();
    assert_eq!(s.groups.seen(), vec![], "nothing is emitted before a group exists");
    let (text, is_error) = c.call_and_wait(10, "create_group", json!({ "name": "SN2 study", "parent_id": "p" }));
    assert!(!is_error, "{text}");
    let seen = s.groups.seen();
    assert_eq!(seen.len(), 1, "GROUPS-EMIT: a created group emits groups:changed once: {seen:?}");
    assert!(seen[0].lock_free, "GROUPS-LOCK-FREE: DbState was held during the emit: {seen:?}");
    assert_eq!(
        (seen[0].groups_committed, seen[0].audit_committed),
        (2, 1),
        "GROUPS-AFTER-COMMIT: the group and its audit row were not committed when the event fired: {seen:?}"
    );
    let (_, is_error) = c.call_and_wait(11, "create_group", json!({ "name": "child", "parent_id": json_of(&text)["group_id"] }));
    assert!(!is_error);
    assert_eq!(s.groups.seen().len(), 2, "each created group emits once");
    assert_eq!(s.groups.job_status.lock().unwrap().len(), 0, "create_group emits no job:status");
}

/// Nothing is announced for a group that was not created: a blank name and an unknown parent are
/// refused before or inside the transaction, an insert that fails inside it (a trigger aborts it
/// here) rolls back with its audit row, and so does one the root-set post-condition catches (a
/// trigger nulls a parent as the group is inserted: B7 amendment, item 14's seam, end to end). Once
/// the triggers are gone the same call is announced, so the silence above is the refusal's and not
/// the fixture's. Tags `GROUPS-NO-EMIT-ON-FAILURE`, `ctl:root_set` (drop `check_roots_unchanged` →
/// the call succeeds, `k` becomes a project and the call is announced → red).
#[test]
fn create_group_announces_nothing_for_a_refused_or_failed_insert() {
    let s = served("m3b-groups-refused", project);
    let mut c = s.client();

    let (text, is_error) = c.call_and_wait(10, "create_group", json!({ "name": "   ", "parent_id": "p" }));
    assert!(is_error && text.contains("empty"), "{text}");
    let (text, is_error) = c.call_and_wait(11, "create_group", json!({ "name": "x", "parent_id": "no-such" }));
    assert!(is_error && text.contains("does not exist"), "{text}");
    s.db.conn
        .execute_batch("CREATE TRIGGER no_groups BEFORE INSERT ON groups BEGIN SELECT RAISE(ABORT, 'insert refused by the test'); END;")
        .unwrap();
    let (text, is_error) = c.call_and_wait(12, "create_group", json!({ "name": "doomed", "parent_id": "p" }));
    assert!(is_error, "the insert failed: {text}");
    assert_eq!(s.groups.seen(), vec![], "GROUPS-NO-EMIT-ON-FAILURE: a refused or failed insert emitted groups:changed");
    let groups: i64 = s.db.conn.query_row("SELECT COUNT(*) FROM groups", [], |r| r.get(0)).unwrap();
    assert_eq!(groups, 1, "the failed insert left nothing behind");
    s.db.conn.execute_batch("DROP TRIGGER no_groups").unwrap();

    s.db.conn.execute("INSERT INTO groups (id, name, parent_id) VALUES ('k', 'step', 'p')", []).unwrap();
    s.db.conn
        .execute_batch("CREATE TRIGGER null_a_parent AFTER INSERT ON groups BEGIN UPDATE groups SET parent_id = NULL WHERE id = 'k'; END;")
        .unwrap();
    let (text, is_error) = c.call_and_wait(13, "create_group", json!({ "name": "doomed", "parent_id": "k" }));
    assert!(is_error && text.contains("the set of projects changed"), "[ctl:root_set] {text}");
    let roots: i64 = s.db.conn.query_row("SELECT COUNT(*) FROM groups WHERE parent_id IS NULL", [], |r| r.get(0)).unwrap();
    let groups: i64 = s.db.conn.query_row("SELECT COUNT(*) FROM groups", [], |r| r.get(0)).unwrap();
    assert_eq!((roots, groups), (1, 2), "[ctl:root_set] rolled back: no new group, k still under p");
    assert!(audit_rows_conn(&s.db.conn).unwrap().is_empty(), "[ctl:root_set] no audit row");
    assert_eq!(s.groups.seen(), vec![], "[ctl:root_set] nothing is announced");
    s.db.conn.execute_batch("DROP TRIGGER null_a_parent").unwrap();

    let (text, is_error) = c.call_and_wait(14, "create_group", json!({ "name": "fine", "parent_id": "k" }));
    assert!(!is_error, "{text}");
    assert_eq!(s.groups.seen().len(), 1, "the same call, with the triggers gone, is announced");
}

/// The emit is isolated from a panic (the group is committed; the answer still goes out). Tag
/// `GROUPS-EMIT-PANIC`.
#[test]
fn a_panicking_groups_emit_is_contained() {
    struct PanicEmit;
    impl StatusEmit for PanicEmit {
        fn job_status(&self, _: &str, _: JobStatus) {}
        fn groups_changed(&self) {
            panic!("the groups:changed emit panics");
        }
    }
    let r = std::panic::catch_unwind(|| announce_groups_changed(&PanicEmit));
    assert!(r.is_ok(), "GROUPS-EMIT-PANIC: a panic in the emit escaped the tool");
}

// ----- wait_for_jobs -----

/// Over the wire: a differing status and a mistyped id are answered at once; `timeout_s` 0 checks
/// once; above 600 the result says it was capped (answered at once here, so no real wait).
#[test]
fn wait_for_jobs_answers_at_once_and_reports_the_cap() {
    let s = served("m3b-wait", |_| {});
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(10, "wait_for_jobs", json!({ "known": { "m1": "running", "m1-typo": "queued" } }));
    assert!(!is_error, "{text}");
    let r = json_of(&text);
    assert_eq!(r["timed_out"], false);
    assert_eq!(
        r["changed"],
        json!([
            { "job_id": "m1", "known_status": "running", "current_status": "queued" },
            { "job_id": "m1-typo", "known_status": "queued", "current_status": "gone" }
        ])
    );
    let (text, _) = c.call_and_wait(11, "wait_for_jobs", json!({ "known": { "m1": "queued" }, "timeout_s": 0 }));
    let once = json_of(&text);
    assert_eq!((once["timed_out"].clone(), once["changed"].clone(), once["waited_s"].clone()), (json!(true), json!([]), json!(0)));
    let (text, _) = c.call_and_wait(12, "wait_for_jobs", json!({ "known": { "r1": "queued" }, "timeout_s": 5000 }));
    let capped = json_of(&text);
    assert_eq!((capped["effective_timeout_s"].clone(), capped["timeout_clamped"].clone()), (json!(600), json!(true)));
    let (text, is_error) = c.call_and_wait(13, "wait_for_jobs", json!({ "known": {} }));
    assert!(is_error && text.contains("`known` is empty"), "{text}");
}

/// A `wait_for_jobs` ends when its client hangs up, and its permit returns: four waits fill one
/// connection's permits; the client hangs up; within a tick the waits end, every permit returns, and
/// the connection's slot frees, so with the other three slots taken a new client is still served.
/// Tag `WAIT-CLOSED-PERMIT`.
#[test]
fn a_wait_ends_when_its_client_hangs_up_and_its_permit_returns() {
    let s = served("m3b-closed", |_| {});
    let mut waiter = s.client();
    let conn = s.live_connection();
    for id in 10..14 {
        waiter.call(id, "wait_for_jobs", json!({ "known": { "r1": "running" }, "timeout_s": 600 }));
    }
    assert!(eventually(SOON, || conn.in_flight() == 4), "four waits hold the four permits");
    let mut others: Vec<Client> = (0..CONNECTIONS - 1).map(|_| s.client()).collect();
    drop(waiter); // the client hangs up

    // `closed` at the read EOF, the waits' next tick (2 s), then rmcp's response drain (up to 5 s).
    assert!(
        eventually(Duration::from_secs(15), || conn.in_flight() == 0),
        "WAIT-CLOSED-PERMIT: the waits still hold {} permits after the client hung up",
        conn.in_flight()
    );
    let served_again = eventually(Duration::from_secs(15), || {
        let mut c = Client::connect(&s.scratch.paths().socket);
        c.set_read_timeout(Duration::from_millis(500));
        c.request(1, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } }));
        c.response(1).is_some_and(|r| r.get("result").is_some())
    });
    assert!(served_again, "WAIT-CLOSED-PERMIT: the waiter's slot never freed");
    for o in others.iter_mut() {
        o.request(2, "tools/list", json!({}));
        assert!(o.response(2).is_some(), "the other connections still work");
    }
}

// ----- size, as the client receives it -----

/// The largest answer of each tool, read through the socket, stays under the cap: a wait naming
/// [`KNOWN_MAX`] jobs whose ids are [`JOB_ID_MAX_BYTES`] control characters (6 bytes each once
/// escaped), all gone; a group name of 200 four-byte characters; a cancel of a job whose id is
/// [`JOB_ID_MAX_BYTES`] long (dispatched; the id is echoed twice, in `job_id` and in the bounded
/// `detail`). Tag `CAP-M3B`.
#[test]
fn the_largest_answer_of_each_m3b_tool_fits_as_the_client_receives_it() {
    let s = served("m3b-cap", |db| {
        project(db);
        let g: String = db.conn.query_row("SELECT id FROM mcp_grants", [], |r| r.get(0)).unwrap();
        db.job(&"q".repeat(JOB_ID_MAX_BYTES), "running", Some(&g));
    });
    let mut c = s.client();

    let known: serde_json::Map<String, Value> = (0..KNOWN_MAX)
        .map(|i| {
            let id: String = std::iter::once(char::from(b'A' + (i % 26) as u8))
                .chain(std::iter::once(char::from(b'a' + (i / 26) as u8)))
                .chain(std::iter::repeat('\u{1}').take(JOB_ID_MAX_BYTES - 2))
                .collect();
            (id, json!("cancelling"))
        })
        .collect();
    let (text, is_error) = c.call_and_wait(10, "wait_for_jobs", json!({ "known": known, "timeout_s": 0 }));
    assert!(!is_error, "CAP-M3B: wait_for_jobs at its bounds was not served: {}", &text[..text.len().min(300)]);
    assert!(text.len() <= RESULT_CAP_BYTES, "CAP-M3B: wait_for_jobs: {} bytes", text.len());
    assert_eq!(json_of(&text)["changed"].as_array().unwrap().len(), KNOWN_MAX);

    let (text, is_error) = c.call_and_wait(11, "create_group", json!({ "name": "𝄞".repeat(200), "parent_id": "p" }));
    assert!(!is_error && text.len() <= RESULT_CAP_BYTES, "CAP-M3B: create_group: {text}");

    // A running job with the longest id, dispatched by the scratch world: the answer's texts are bounded.
    let (text, is_error) = c.call_and_wait(12, "cancel_job", json!({ "job_id": "q".repeat(JOB_ID_MAX_BYTES) }));
    assert!(!is_error && text.len() <= RESULT_CAP_BYTES, "CAP-M3B: cancel_job: {text}");
}

// ----- threads -----

/// Every M3b tool's work runs on Tauri's blocking pool, never on an async worker of the runtime:
/// `cancel_job`'s world (the cancel core takes `DbState`, a sync mutex, and may make ssh calls),
/// `create_group`'s database work, and every read of `wait_for_jobs`' reader. Tags `V-BLOCKING`,
/// `V-WITHDB`, `V-WAIT-READ` (the verifier's MED-1, M3b Part B).
#[test]
fn every_m3b_tools_work_runs_on_the_blocking_pool() {
    let s = served("m3b-threads", project);
    let mut c = s.client();
    s.recording.take();

    let (text, is_error) = c.call_and_wait(10, "cancel_job", json!({ "job_id": "m1" }));
    assert!(!is_error, "{text}");
    let ran = s.cancel.ran.lock().unwrap().clone();
    assert_eq!(ran, vec![Ran::BlockingPool], "V-BLOCKING: cancel_job's world ran off the blocking pool: {ran:?}");

    let (text, is_error) = c.call_and_wait(11, "create_group", json!({ "name": "threads", "parent_id": "p" }));
    assert!(!is_error, "{text}");
    let touches = s.recording.take();
    assert!(!touches.is_empty(), "create_group reached the database");
    assert!(touches.iter().all(|t| t.ran == Ran::BlockingPool), "V-WITHDB: create_group touched DbState off the blocking pool: {touches:?}");

    let (text, is_error) = c.call_and_wait(12, "wait_for_jobs", json!({ "known": { "r1": "running" }, "timeout_s": 0 }));
    assert!(!is_error, "{text}");
    let touches = s.recording.take();
    assert!(!touches.is_empty(), "wait_for_jobs read the database");
    assert!(touches.iter().all(|t| t.ran == Ran::BlockingPool), "V-WAIT-READ: wait_for_jobs read DbState off the blocking pool: {touches:?}");
}
