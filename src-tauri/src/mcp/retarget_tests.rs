//! Tests for Anton's retarget of a Claude draft (ADR-027 M4d amendment, items 3–5 and 9): the
//! re-fitted `%maxcore`, the stored target, the reasons and the `app:retarget` audit row; every
//! refusal; the post-condition of the edit; phase 2's compare-and-swap and run-target re-check; the
//! audit row's transaction; and phase 1 calling the preflight with no lock held.
//!
//! Each negative control is named `ctl:rt_*` in its assertion message, so a verifier can find it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Mutex;

use super::audit::{audit_rows_conn, AuditRow, REASON_MESSAGE_MAX_BYTES};
use super::classify::{MemoryVerdict, ProposedReason, Target};
use super::grant::target_of;
use super::preflight::McpMaxcore;
use super::retarget::*;
use super::steps::McpReason;
use super::test_db::TestDb;
use super::tools::clip;
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::memory::{apply_maxcore, read_maxcore};
use crate::models::job::JobStatus;
use crate::poller::PollerSink;

const MEMINFO: &str = "MemTotal:       15988408 kB\nMemFree:         2683044 kB\n";
const BODY: &str = "* xyz 0 1\nO 0.0 0.0 0.0\nH 0.0 0.76 0.59\nH 0.0 -0.76 0.59\n*\n";

fn input(maxcore: u64) -> String {
    format!("! wB97X-3c CPCM(DMF) Opt\n%maxcore {maxcore}\n{BODY}")
}

fn server(id: &str) -> Target {
    Target::Server { profile_id: id.into() }
}

fn reason(row: &str, message: &str) -> McpReason {
    McpReason { row: row.into(), message: message.into() }
}

fn p4(verdict: MemoryVerdict) -> McpReason {
    McpReason::proposed(&ProposedReason::Memory(verdict))
}

/// A scratch database with three server profiles:
/// - `p-uni` ("uni"): a run target whose memory facts are known — `%maxcore` 2300, the verdict `Fits`;
/// - `p-dark` ("dark"): a run target whose memory facts are unknown — the server default 2000, `Unknown`;
/// - `p-unver` ("unverified"): never verified, so not a run target.
///
/// This machine's `%maxcore` is 1600 (the fixture's meminfo), so every pair of targets differs.
struct World {
    db: TestDb,
    state: DbState,
    meminfo: PathBuf,
}

impl World {
    fn new(tag: &str) -> World {
        let db = TestDb::new(tag);
        let meminfo = db.dir.join("meminfo");
        std::fs::write(&meminfo, MEMINFO).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO server_profiles (id, name, host, remote_orca_path, remote_scratch_dir, core_mask, core_count, \
                     verified_at, mem_total_kib, disk_avail_bytes) VALUES
                    ('p-uni', 'uni', 'uni', '/opt/orca/orca', '/s', '0-23', 24, '2026-12-18 10:00:00', 65795232, 78360924160),
                    ('p-dark', 'dark', 'lab', '/opt/orca/orca', '/s', '0-7', 8, '2026-12-18 10:00:00', NULL, NULL),
                    ('p-unver', 'unverified', 'lab2', '/opt/orca/orca', '/s', '0-7', 8, NULL, 65795232, 78360924160);",
            )
            .unwrap();
        let state = DbState(Mutex::new(db.open_another()));
        World { db, state, meminfo }
    }

    fn app(&self) -> AppRetargetWorld<'_> {
        AppRetargetWorld { db: &self.state, meminfo: &self.meminfo, data_dir: &self.db.dir }
    }

    fn probe(&self) -> Probe<'_> {
        Probe { app: self.app(), seen: RefCell::new(Vec::new()) }
    }

    /// The value `create_job` (and a retarget) fits for `target`.
    fn fitted(&self, target: &Target) -> u64 {
        self.app().maxcore(target).unwrap().mib
    }

    /// A PROPOSED Claude draft stored for `target` (`None`: a legacy draft), its input fitted for it.
    fn draft(&self, id: &str, target: Option<&str>, reasons: &[McpReason]) {
        let maxcore = target.map_or(2000, |t| self.fitted(&target_of(t.to_string())));
        self.draft_with(id, target, reasons, &input(maxcore));
    }

    fn draft_with(&self, id: &str, target: Option<&str>, reasons: &[McpReason], input: &str) {
        let reasons = serde_json::to_string(reasons).unwrap();
        self.db
            .conn
            .execute(
                "INSERT INTO jobs (id, title, input_content, status, origin, mcp_target, mcp_reasons) \
                 VALUES (?1, 't', ?2, 'draft', 'mcp', ?3, ?4)",
                rusqlite::params![id, input, target, reasons],
            )
            .unwrap();
    }

    fn sql(&self, sql: &str) {
        self.db.conn.execute_batch(sql).unwrap();
    }

    /// The columns a retarget writes: (input, mcp_target, reasons).
    fn row(&self, id: &str) -> (String, Option<String>, Vec<McpReason>) {
        let (input, target, reasons): (String, Option<String>, Option<String>) = self
            .db
            .conn
            .query_row("SELECT input_content, mcp_target, mcp_reasons FROM jobs WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        (input, target, reasons.map_or_else(Vec::new, |j| serde_json::from_str(&j).unwrap()))
    }

    fn audit(&self) -> Vec<AuditRow> {
        audit_rows_conn(&self.db.conn).unwrap()
    }

    fn retarget(&self, id: &str, target: Option<&str>) -> Result<Retargeted, AppError> {
        retarget_mcp_draft_core(&self.app(), id, target)
    }
}

/// The world a test drives phase 1 through: the app's preflight, with `try_lock` recorded inside each
/// callback. A callback reached with the lock held answers an error at once — calling the real core
/// there would deadlock (the `step_b_tests` pattern).
struct Probe<'a> {
    app: AppRetargetWorld<'a>,
    seen: RefCell<Vec<(&'static str, bool)>>,
}

impl Probe<'_> {
    fn free(&self, which: &'static str) -> Result<(), AppError> {
        let free = self.app.db.0.try_lock().is_ok();
        self.seen.borrow_mut().push((which, free));
        if free {
            Ok(())
        } else {
            Err(AppError::Internal(format!("phase 1 called {which} with the database lock held")))
        }
    }
}

impl RetargetWorld for Probe<'_> {
    fn db(&self) -> &DbState {
        self.app.db
    }

    fn maxcore(&self, target: &Target) -> Result<McpMaxcore, AppError> {
        self.free("maxcore")?;
        self.app.maxcore(target)
    }

    fn verdict(&self, input: &str, target: &Target) -> Result<MemoryVerdict, AppError> {
        self.free("verdict")?;
        self.app.verdict(input, target)
    }
}

// ----- the core -----------------------------------------------------------------------------------

/// A retarget re-fits `%maxcore` for the new target and stores that target (M4d items 3 and 9): a
/// uni draft moved to this machine stores `local` and `mcp_maxcore(local)`, and one moved to `dark`
/// stores `p-dark` and `mcp_maxcore(dark)`. Every pair of targets has a different fitted value
/// (asserted first), so neither equality can hold by coincidence. The answer carries both targets, both
/// values and the verdict. NEGATIVE CONTROLS: `ctl:rt_refit` — phase 1 edits with `maxcore_before`
/// instead of the fitted value → red; `ctl:rt_target` — phase 2 writes `from` (the old target) as
/// `mcp_target` → red.
#[test]
fn a_retarget_refits_maxcore_for_the_new_target_and_stores_it() {
    let w = World::new("rt-refit");
    let (uni, dark, local) = (w.fitted(&server("p-uni")), w.fitted(&server("p-dark")), w.fitted(&Target::Local));
    assert!(uni != local && uni != dark && dark != local, "the fixture must tell the targets apart: {uni} {dark} {local}");
    w.draft("a", Some("p-uni"), &[]);
    w.draft("b", Some("p-uni"), &[]);

    let r = w.retarget("a", None).expect("uni → this machine");
    let (input, target, _) = w.row("a");
    assert_eq!(target.as_deref(), Some("local"), "[ctl:rt_target] the new target is stored");
    assert_eq!(read_maxcore(&input), Ok(Some(local)), "[ctl:rt_refit] %maxcore is this machine's");
    assert_eq!((r.from.as_str(), r.to.as_str(), r.maxcore_before, r.maxcore_after), ("p-uni", "local", uni, local));
    assert_eq!(r.job.mcp_target.as_deref(), Some("local"));
    assert_eq!(r.job.input_content, input);

    let r = w.retarget("b", Some("p-dark")).expect("uni → dark");
    let (input, target, _) = w.row("b");
    assert_eq!(target.as_deref(), Some("p-dark"), "[ctl:rt_target] the new target is stored");
    assert_eq!(read_maxcore(&input), Ok(Some(dark)), "[ctl:rt_refit] %maxcore is dark's");
    assert_eq!((r.maxcore_before, r.maxcore_after, r.verdict), (uni, dark, MemoryVerdict::Unknown));
    assert_eq!(r.job.status.as_str(), "draft", "the draft stays a draft (PROPOSED)");
    assert_eq!(r.job.grant_id, None, "no grant is touched");
}

/// P4 is recomputed in both directions (M4d items 4 and 9), on a pair of targets whose verdicts
/// differ: a dark draft (`Unknown`, P4) moved to uni (`Fits`) loses its P4, and the `retarget` row
/// carries the old P4's text; a uni draft (`Fits`) moved to dark gains a new `Unknown` P4 after the
/// `retarget` row. NEGATIVE CONTROLS: `ctl:rt_p4_kept` — keep the stored P4 rows (no filter) → red;
/// `ctl:rt_p4_missing` — never append the new P4 → red; `ctl:rt_p4_text` — drop the "; was P4" suffix
/// → red.
#[test]
fn p4_is_recomputed_for_the_new_target_in_both_directions() {
    let w = World::new("rt-p4");
    let old = p4(MemoryVerdict::Unknown);
    w.draft("dark", Some("p-dark"), &[old.clone()]);
    w.draft("uni", Some("p-uni"), &[]);

    let r = w.retarget("dark", Some("p-uni")).unwrap();
    assert_eq!(r.verdict, MemoryVerdict::Fits);
    let (_, _, reasons) = w.row("dark");
    assert!(reasons.iter().all(|x| x.row != "P4"), "[ctl:rt_p4_kept] the old P4 described dark: {reasons:?}");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert_eq!(reasons[0].row, RETARGET_ROW);
    assert!(
        reasons[0].message.ends_with(&format!("; was P4: {}", old.message)),
        "[ctl:rt_p4_text] the retarget row keeps why Claude's call was proposed: {}",
        reasons[0].message
    );

    let r = w.retarget("uni", Some("p-dark")).unwrap();
    assert_eq!(r.verdict, MemoryVerdict::Unknown);
    let (_, _, reasons) = w.row("uni");
    assert_eq!(reasons.last(), Some(&p4(MemoryVerdict::Unknown)), "[ctl:rt_p4_missing] dark's memory is unknown: {reasons:?}");
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert_eq!(reasons[0].row, RETARGET_ROW);
    assert!(!reasons[0].message.contains("was P4"), "no P4 was removed: {}", reasons[0].message);
}

/// Every row that does not depend on the target keeps its place (M4d item 4): P1, P2, P3, P5, a
/// step-C `submit` and a reconciliation `interrupted`, in their stored order, then the `retarget` row
/// and the new P4. NEGATIVE CONTROL (`ctl:rt_order`): drop the kept rows, or put the appended rows
/// first → red.
#[test]
fn every_other_reason_keeps_its_place() {
    let w = World::new("rt-order");
    let stored = vec![
        reason("P1", "a new species"),
        reason("P2", "%geom: Scan"),
        reason("P4", "the memory preflight warns for this target (RAM or free disk)"),
        reason("P3", "a frequency job needs a converged optimization"),
        reason("P5", "the target is not in the grant"),
        McpReason::submit_refused("the slot is busy"),
        McpReason::interrupted(),
    ];
    w.draft("j", Some("p-uni"), &stored);
    w.retarget("j", Some("p-dark")).unwrap();
    let (_, _, reasons) = w.row("j");
    let rows: Vec<&str> = reasons.iter().map(|r| r.row.as_str()).collect();
    assert_eq!(rows, ["P1", "P2", "P3", "P5", "submit", "interrupted", RETARGET_ROW, "P4"], "[ctl:rt_order] {reasons:?}");
    let kept: Vec<&McpReason> = stored.iter().filter(|r| r.row != "P4").collect();
    assert_eq!(reasons[..6].iter().collect::<Vec<_>>(), kept, "[ctl:rt_order] the kept rows are byte-equal");
}

/// The `retarget` row names both targets — a profile by its name and id, this machine in words, a
/// deleted profile by its id alone — and both `%maxcore` values (M4d item 4). A second retarget
/// appends a second row, so the chain stays readable. NEGATIVE CONTROL (`ctl:rt_row`): drop the id
/// from a profile's words, or either `%maxcore` value → red.
#[test]
fn the_retarget_row_names_both_targets_and_both_values() {
    let w = World::new("rt-row");
    let (uni, dark, local) = (w.fitted(&server("p-uni")), w.fitted(&server("p-dark")), w.fitted(&Target::Local));
    w.draft("j", Some("p-uni"), &[]);
    w.retarget("j", None).unwrap();
    w.retarget("j", Some("p-dark")).unwrap();
    let (_, _, reasons) = w.row("j");
    let messages: Vec<&str> = reasons.iter().filter(|r| r.row == RETARGET_ROW).map(|r| r.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            format!("%maxcore {uni} → {local}: Anton moved it from uni (p-uni) to this machine"),
            format!("%maxcore {local} → {dark}: Anton moved it from this machine to dark (p-dark)"),
        ],
        "[ctl:rt_row]"
    );

    // A draft whose stored profile was deleted is named by its id alone.
    w.draft_with("gone", Some("p-gone"), &[], &input(2000));
    w.retarget("gone", Some("p-uni")).unwrap();
    let (_, _, reasons) = w.row("gone");
    assert_eq!(reasons[0].message, format!("%maxcore 2000 → {uni}: Anton moved it from p-gone to uni (p-uni)"), "[ctl:rt_row]");
}

/// Long names and a long old P4 (M4d items 4 and 9): with two 200-byte profile names, the message
/// still holds both `%maxcore` values and both ids, fits [`REASON_MESSAGE_MAX_BYTES`] by `clip`'s own
/// measure (so `bounded_reasons` never cuts it again), and only the "; was P4" suffix is cut. NEGATIVE
/// CONTROL (`ctl:rt_clip`): no clip on the names → red; no clip on the names with the whole message
/// clipped instead of the suffix → red.
#[test]
fn long_names_and_a_long_p4_still_fit_with_both_values() {
    let w = World::new("rt-clip");
    let long = |c: char| c.to_string().repeat(200);
    w.sql(&format!("UPDATE server_profiles SET name = '{}' WHERE id = 'p-uni'; UPDATE server_profiles SET name = '{}' WHERE id = 'p-dark';", long('u'), long('d')));
    let old = reason("P4", &format!("the memory preflight warns {}", long('x')));
    w.draft("j", Some("p-uni"), &[old]);
    let (uni, dark) = (w.fitted(&server("p-uni")), w.fitted(&server("p-dark")));
    w.retarget("j", Some("p-dark")).unwrap();
    let (_, _, reasons) = w.row("j");
    let m = &reasons[0].message;
    assert!(!clip(m, REASON_MESSAGE_MAX_BYTES).1, "[ctl:rt_clip] {} bytes: {m}", m.len());
    assert!(m.starts_with(&format!("%maxcore {uni} → {dark}: Anton moved it from ")), "[ctl:rt_clip] {m}");
    assert!(m.contains("(p-uni) to ") && m.contains("(p-dark); was P4: the memory preflight warns"), "[ctl:rt_clip] {m}");
    assert!(m.ends_with('…'), "the suffix was cut: {m}");
    // The audit row shows the same message, uncut by its own bound.
    assert_eq!(&w.audit()[0].reasons[0].message, m);
}

/// The message builder alone (pure): no P4 → no suffix; several P4 → joined by "; ".
#[test]
fn the_message_joins_every_removed_p4() {
    assert_eq!(retarget_message(2300, 1600, "uni (p-uni)", "this machine", &[]), "%maxcore 2300 → 1600: Anton moved it from uni (p-uni) to this machine");
    assert_eq!(
        retarget_message(1, 2, "a", "b", &["one", "two"]),
        "%maxcore 1 → 2: Anton moved it from a to b; was P4: one; two"
    );
}

/// What a refusal leaves: the row as it was and no audit row.
fn assert_untouched(w: &World, id: &str, before: &(String, Option<String>, Vec<McpReason>), what: &str) {
    assert_eq!(&w.row(id), before, "{what}: the row was changed");
    assert!(w.audit().is_empty(), "{what}: an audit row was written");
}

/// Every refusal of M4d item 3, each with nothing written and **its own words** (so a refusal that
/// only phase 2's compare-and-swap caught does not pass for it): a user draft, a draft in step B, a
/// non-draft, a legacy draft and an automatic-retry draft (`Conflict`); a profile that is not a run
/// target (`Backend`) and one that does not exist (`NotFound`); the stored target itself (`Invalid`);
/// an input with no `%maxcore` and one with two (`Conflict`). NEGATIVE CONTROL (`ctl:rt_refusals`):
/// remove any one check from `retargetable`, `check_run_target_conn`, the same-target test or the
/// `read_maxcore` gate → its case is accepted, or refused only by phase 2's `WHERE` → red.
#[test]
fn every_refusal_writes_nothing() {
    let w = World::new("rt-refuse");
    w.draft("ok", Some("p-uni"), &[]);
    w.sql(&format!(
        "INSERT INTO jobs (id, title, input_content, status) VALUES ('user', 't', '{}', 'draft');",
        input(2000)
    ));
    w.draft("queued", Some("p-uni"), &[]);
    w.sql("UPDATE jobs SET status = 'queued' WHERE id = 'queued';");
    w.draft("legacy", None, &[]);
    w.draft("retry", Some("p-uni"), &[]);
    w.sql("UPDATE jobs SET auto_retry = 1 WHERE id = 'retry';");
    w.draft_with("nomax", Some("p-uni"), &[], &format!("! wB97X-3c CPCM(DMF) Opt\n{BODY}"));
    w.draft_with("twomax", Some("p-uni"), &[], &format!("! wB97X-3c CPCM(DMF) Opt\n%maxcore 1000\n%maxcore 2000\n{BODY}"));
    // A charged draft in step B (the v24 CHECK wants a grant with `mcp_state`).
    let g = super::test_db::grant(&w.db.conn, 5, 5);
    w.draft("submitting", Some("p-uni"), &[]);
    w.sql(&format!("UPDATE jobs SET grant_id = '{}', mcp_state = 'submitting', mcp_reasons = NULL WHERE id = 'submitting';", g.id));

    let conflict = |words: &'static str| move |e: &AppError| matches!(e, AppError::Conflict(m) if m.contains(words));
    let cases: [(&str, Option<&str>, Box<dyn Fn(&AppError) -> bool>); 10] = [
        ("user", Some("p-dark"), Box::new(conflict("cannot be retargeted: it is not Claude's draft (origin = user)"))),
        ("submitting", Some("p-dark"), Box::new(conflict("cannot be retargeted: Claude is submitting it"))),
        ("queued", Some("p-dark"), Box::new(conflict("cannot be retargeted: it is 'queued'; only a draft can be retargeted"))),
        ("legacy", Some("p-dark"), Box::new(conflict(super::steps::LEGACY_DRAFT_NOTE))),
        ("retry", Some("p-dark"), Box::new(conflict("cannot be retargeted: it is an automatic retry"))),
        ("ok", Some("p-unver"), Box::new(|e: &AppError| matches!(e, AppError::Backend(m) if m.contains("not a run target")))),
        ("ok", Some("p-nope"), Box::new(|e: &AppError| matches!(e, AppError::NotFound(_)))),
        ("ok", Some("p-uni"), Box::new(|e: &AppError| matches!(e, AppError::Invalid(m) if m.contains("already set to run on p-uni")))),
        ("nomax", Some("p-dark"), Box::new(conflict("cannot be retargeted: its input sets no %maxcore"))),
        ("twomax", Some("p-dark"), Box::new(conflict("cannot be retargeted: cannot read the input's memory setting: 2 %maxcore lines"))),
    ];
    for (id, target, expected) in cases {
        let before = w.row(id);
        let r = w.retarget(id, target);
        match &r {
            Err(e) if expected(e) => {}
            other => panic!("[ctl:rt_refusals] {id} → {target:?}: {other:?}"),
        }
        assert_untouched(&w, id, &before, &format!("{id} → {target:?}"));
    }
    // `Some("local")` is a profile named "local", as in `submit_job`: not found, never this machine.
    assert!(matches!(w.retarget("ok", Some("local")), Err(AppError::NotFound(_))));
}

/// `retargetable` itself refuses a job that is not Claude's even when it carries a target (pure, on an
/// in-memory row: the v25 CHECK keeps such a row out of the database, so only the predicate can show
/// its `origin` test). NEGATIVE CONTROL (`ctl:rt_origin`): drop the `origin` test → red.
#[test]
fn retargetable_refuses_a_user_job_even_with_a_target() {
    let w = World::new("rt-origin");
    w.sql(&format!("INSERT INTO jobs (id, title, input_content, status) VALUES ('user', 't', '{}', 'draft');", input(2000)));
    let mut job = crate::commands::jobs::get_job_conn(&w.db.conn, "user").unwrap();
    job.mcp_target = Some("p-uni".into());
    let r = retargetable(&job);
    assert!(matches!(&r, Err(AppError::Conflict(m)) if m.contains("not Claude's draft")), "[ctl:rt_origin] {r:?}");
}

/// A draft whose stored profile was deleted may be retargeted (M4d item 3: a case the retarget fixes).
/// NEGATIVE CONTROL (`ctl:rt_deleted`): have phase 1 look the stored profile up (and refuse
/// `NotFound`) → red.
#[test]
fn a_deleted_profiles_draft_may_be_retargeted() {
    let w = World::new("rt-deleted");
    w.draft_with("gone", Some("p-gone"), &[], &input(2000));
    let r = w.retarget("gone", None);
    assert!(r.is_ok(), "[ctl:rt_deleted] {r:?}");
    assert_eq!(w.row("gone").1.as_deref(), Some("local"));
}

/// The post-condition of the edit, pure (M4d item 3): the right edit passes; a wrong value, a byte
/// changed elsewhere, a moved line, an extra line, a changed line ending and a second `%maxcore` each
/// fail.
#[test]
fn the_edit_post_condition_accepts_only_the_maxcore_line() {
    let before = input(2300);
    let good = apply_maxcore(&before, 1600).unwrap();
    assert_eq!(check_maxcore_edit(&before, &good, 1600), Ok(()));
    assert!(check_maxcore_edit(&before, &good, 1700).is_err(), "the value is not the fitted one");
    assert!(check_maxcore_edit(&before, &good.replace("0.76", "0.77"), 1600).is_err(), "a coordinate changed");
    assert!(check_maxcore_edit(&before, &good.replace("Opt\n%maxcore 1600\n", "%maxcore 1600\nOpt\n"), 1600).is_err(), "moved");
    assert!(check_maxcore_edit(&before, &format!("{good}\n"), 1600).is_err(), "an extra line");
    assert!(check_maxcore_edit(&before, &good.replace("%maxcore 1600\n", "%maxcore 1600\r\n"), 1600).is_err(), "line ending");
    assert!(check_maxcore_edit(&before, &good.replace("! wB97X", "! wB97X-D4"), 1600).is_err(), "the header changed");
    let crlf = before.replace('\n', "\r\n");
    assert_eq!(check_maxcore_edit(&crlf, &apply_maxcore(&crlf, 1600).unwrap(), 1600), Ok(()), "a CRLF input keeps its endings");
}

/// A wrong edit fed through the seam is refused by the post-condition before anything is written
/// (M4d items 3 and 9): `Internal`, the job unchanged, no audit row. NEGATIVE CONTROL
/// (`ctl:rt_postcondition`): drop the `check_maxcore_edit` call from phase 1 → the wrong edit is
/// written → red.
#[test]
fn a_wrong_edit_is_refused_and_nothing_is_written() {
    let w = World::new("rt-wrong-edit");
    w.draft("j", Some("p-uni"), &[]);
    let before = w.row("j");
    let wrong = |input: &str, m: u64| apply_maxcore(input, m).map(|s| s.replace("0.76", "0.77"));
    let r = retarget_with(&w.app(), "j", Some("p-dark"), wrong);
    assert!(matches!(&r, Err(AppError::Internal(m)) if m.contains("post-condition")), "[ctl:rt_postcondition] {r:?}");
    assert_untouched(&w, "j", &before, "[ctl:rt_postcondition]");
}

/// Phase 2 re-checks what phase 1 read (M4d items 3 and 9): a change to the row's `input_content`, or
/// to its `mcp_target`, between the two phases is a `Conflict` "the draft changed …", and nothing is
/// written. NEGATIVE CONTROL (`ctl:rt_cas`): drop the compare in phase 2 (and the `AND mcp_target = ?5
/// AND input_content = ?6` of its UPDATE) → red.
#[test]
fn phase_2_refuses_a_row_that_changed_since_phase_1() {
    let w = World::new("rt-cas");
    for (id, mutation) in [
        ("input", "UPDATE jobs SET input_content = input_content || '\n' WHERE id = 'input'"),
        ("target", "UPDATE jobs SET mcp_target = 'p-dark' WHERE id = 'target'"),
    ] {
        w.draft(id, Some("p-uni"), &[]);
        let plan = plan_retarget_with(&w.app(), id, None, apply_maxcore).unwrap();
        w.sql(mutation);
        let before = w.row(id);
        let r = commit_retarget_conn(&w.state.lock().unwrap(), &plan);
        assert!(matches!(&r, Err(AppError::Conflict(m)) if m.contains(CHANGED_WHILE_RETARGETING)), "[ctl:rt_cas] {id}: {r:?}");
        assert_untouched(&w, id, &before, &format!("[ctl:rt_cas] {id}"));
    }
}

/// Phase 2 re-reads the new profile and re-runs `run_target` (M4d items 3 and 9): a profile phase 1
/// saw as a run target, unverified between the phases, is refused and nothing is written. NEGATIVE
/// CONTROL (`ctl:rt_runtarget2`): drop `check_run_target_conn` from phase 2 → red.
#[test]
fn phase_2_refuses_a_target_that_stopped_being_a_run_target() {
    let w = World::new("rt-rt2");
    w.draft("j", Some("p-uni"), &[]);
    let plan = plan_retarget_with(&w.app(), "j", Some("p-dark"), apply_maxcore).unwrap();
    w.sql("UPDATE server_profiles SET verified_at = NULL WHERE id = 'p-dark'");
    let before = w.row("j");
    let r = commit_retarget_conn(&w.state.lock().unwrap(), &plan);
    assert!(matches!(&r, Err(AppError::Backend(m)) if m.contains("not a run target")), "[ctl:rt_runtarget2] {r:?}");
    assert_untouched(&w, "j", &before, "[ctl:rt_runtarget2]");
}

/// The audit row (M4d item 5): `tool = 'app:retarget'`, `args` = `{job_id, from, to}` (target texts),
/// `disposition` NULL, `reasons` = the appended rows (`retarget`, then the new P4), the job's id and its
/// own `grant_id` (NULL for an uncharged proposal). NEGATIVE CONTROL (`ctl:rt_audit`): drop the
/// `append_audit_conn` call → red.
#[test]
fn the_audit_row_records_the_retarget() {
    let w = World::new("rt-audit");
    w.draft("j", Some("p-uni"), &[reason("P1", "a new species")]);
    w.retarget("j", Some("p-dark")).unwrap();
    let rows = w.audit();
    assert_eq!(rows.len(), 1, "[ctl:rt_audit] {rows:?}");
    let row = &rows[0];
    assert_eq!((row.tool.as_str(), row.disposition.as_deref(), row.job_id.as_deref(), row.grant_id.as_deref()), (RETARGET_TOOL, None, Some("j"), None));
    assert_eq!(serde_json::from_str::<serde_json::Value>(&row.args).unwrap(), serde_json::json!({ "job_id": "j", "from": "p-uni", "to": "p-dark" }));
    let (_, _, reasons) = w.row("j");
    assert_eq!(row.reasons, reasons[1..].to_vec(), "the audit row carries the appended rows only");
    assert_eq!(row.reasons.iter().map(|r| r.row.as_str()).collect::<Vec<_>>(), [RETARGET_ROW, "P4"]);
}

/// The audit row rides in phase 2's transaction (M4d items 5 and 9). An `mcp_audit` insert made to
/// fail (a `BEFORE INSERT` trigger that aborts) fails the retarget and leaves the job's input, target
/// and reasons unchanged. NEGATIVE CONTROL (`ctl:rt_audit_tx`): write the audit row after
/// `tx.commit()` → the job is written without its row → red.
#[test]
fn a_failed_audit_row_rolls_the_retarget_back() {
    let w = World::new("rt-audit-tx");
    w.draft("j", Some("p-uni"), &[]);
    w.sql("CREATE TRIGGER no_audit BEFORE INSERT ON mcp_audit BEGIN SELECT RAISE(ABORT, 'no audit'); END;");
    let before = w.row("j");
    let r = w.retarget("j", Some("p-dark"));
    assert!(r.is_err(), "[ctl:rt_audit_tx] {r:?}");
    assert_eq!(w.row("j"), before, "[ctl:rt_audit_tx] the job was written without its audit row");
}

/// The mirror (M4d item 9): a `jobs` UPDATE made to fail leaves no `app:retarget` row, which catches an
/// audit row written first, in a transaction of its own. NEGATIVE CONTROL (`ctl:rt_audit_mirror`):
/// append the audit row on the connection before `begin_immediate` → red.
#[test]
fn a_failed_job_write_leaves_no_audit_row() {
    let w = World::new("rt-audit-mirror");
    w.draft("j", Some("p-uni"), &[]);
    w.sql("CREATE TRIGGER no_update BEFORE UPDATE OF mcp_target ON jobs BEGIN SELECT RAISE(ABORT, 'no update'); END;");
    let before = w.row("j");
    assert!(w.retarget("j", Some("p-dark")).is_err());
    assert_eq!(w.row("j"), before);
    assert!(w.audit().is_empty(), "[ctl:rt_audit_mirror] an audit row without its job write: {:?}", w.audit());
}

/// Phase 1 holds no `DbState` lock while it calls the preflight (M4d items 3 and 9): through the
/// [`RetargetWorld`] seam, `try_lock` succeeds inside both callbacks. The preflight cores lock
/// `DbState` themselves and the mutex is not reentrant, so a breach in the app would deadlock; here
/// it turns red. NEGATIVE CONTROL (`ctl:rt_lock`): call `world.maxcore` (or `world.verdict`) inside
/// phase 1's lock block → red.
#[test]
fn phase_1_calls_the_preflight_with_no_lock_held() {
    let w = World::new("rt-lock");
    w.draft("j", Some("p-uni"), &[]);
    let probe = w.probe();
    let r = retarget_mcp_draft_core(&probe, "j", Some("p-dark"));
    assert_eq!(*probe.seen.borrow(), vec![("maxcore", true), ("verdict", true)], "[ctl:rt_lock] {r:?}");
    assert!(r.is_ok(), "{r:?}");
}

// ----- the announcement ---------------------------------------------------------------------------

/// A `job:status` sink that looks at the database when the event arrives: whether `DbState` is free
/// (`try_lock`), and the stored target the row has by then.
struct StatusProbe<'a> {
    state: &'a DbState,
    seen: Mutex<Vec<(String, JobStatus, bool, Option<String>)>>,
}

impl PollerSink for StatusProbe<'_> {
    fn log(&self, _: &str, _: Vec<String>) {}
    fn convergence(&self, _: &str, _: Vec<crate::convergence::ConvergenceEvent>) {}
    fn log_reset(&self, _: &str) {}
    fn status(&self, job_id: &str, status: JobStatus) {
        let (free, target) = match self.state.0.try_lock() {
            Ok(conn) => {
                let target = conn
                    .query_row("SELECT mcp_target FROM jobs WHERE id = ?1", [job_id], |r| r.get::<_, Option<String>>(0))
                    .unwrap();
                (true, target)
            }
            Err(_) => (false, None),
        };
        self.seen.lock().unwrap().push((job_id.to_string(), status, free, target));
    }
    fn remote_state(&self, _: &str, _: u64, _: Option<&crate::poller::remote_state::RemoteState>) {}
}

/// A committed retarget emits `job:status` once, for that job, with its unchanged status (`draft`),
/// AFTER the commit and OUTSIDE the lock (the command's emit, M4d Part B): when the event arrives the
/// row already holds the new target and `DbState` is free, so a view that re-reads on it sees the
/// retarget and the re-read cannot deadlock. NEGATIVE CONTROLS: `ctl:rt_emit_missing` — never emit →
/// red; `ctl:rt_emit_early` — emit before the core runs → the row still holds the old target → red;
/// `ctl:rt_emit_locked` — emit while holding the `DbState` guard → `try_lock` fails → red.
#[test]
fn a_committed_retarget_announces_job_status_after_the_commit_and_outside_the_lock() {
    let w = World::new("rt-emit");
    w.draft("j", Some("p-uni"), &[]);
    let sink = StatusProbe { state: &w.state, seen: Mutex::new(Vec::new()) };
    retarget_and_announce(&w.app(), &sink, "j", None).expect("uni → this machine");
    assert_eq!(
        *sink.seen.lock().unwrap(),
        vec![("j".to_string(), JobStatus::Draft, true, Some("local".to_string()))],
        "[ctl:rt_emit_missing][ctl:rt_emit_early][ctl:rt_emit_locked]"
    );
}

/// A refused retarget wrote nothing, so it announces nothing. NEGATIVE CONTROL (`ctl:rt_emit_refused`):
/// emit before the `?` on the core's result → the sink hears of a job that did not change → red.
#[test]
fn a_refused_retarget_announces_nothing() {
    let w = World::new("rt-emit-refused");
    w.draft("j", Some("p-uni"), &[]);
    let sink = StatusProbe { state: &w.state, seen: Mutex::new(Vec::new()) };
    assert!(retarget_and_announce(&w.app(), &sink, "j", Some("p-uni")).is_err(), "the same target is a no-op refusal");
    assert!(retarget_and_announce(&w.app(), &sink, "j", Some("p-unver")).is_err(), "not a run target");
    assert!(sink.seen.lock().unwrap().is_empty(), "[ctl:rt_emit_refused] {:?}", sink.seen.lock().unwrap());
}
