//! `get_profile`'s reads, lock scope, rendering and size (ADR-032 §4, §5; unit B11 Part B), on a
//! migrated scratch database with each member's `output.out` in a temporary job directory (no live
//! database). The members are the core tests' shape: the research's `! wB97X-3c … CPCM(DMF)` header,
//! ORCA's banner, and the real 6.1.1 `output.out` tail of `xver/opt_freq_water` with its `Final Gibbs
//! free energy` printing the member's own G. Every gate carries a `[ctl:…]` tag in the assertion that
//! goes red when the gate is removed (`wiki/log.md`, B11 Part B).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::profile::{
    check_echo_bounds, get_profile_with, member_rows_conn, output_ends, read_head, refusal_of, refused_view, render, ProfileAnswer,
    ProfileView, RefusalEntry, RefusedKind, RefusedView, REFUSAL_ENTRY_MAX_BYTES, REFUSAL_JOB_IDS_MAX, TABLE_HEADER, TITLE_MAX_BYTES,
};
use super::test_support::{assert_fits, id36, size_of, unitless_numeric_keys, JobRow};
use super::{ToolError, ECHO_MAX_BYTES, RESULT_CAP_BYTES, REFUSAL_MAX_BYTES};
use crate::commands::settings::DbState;
use crate::mcp::test_db::TestDb;
use crate::models::job::JobStatus;
use crate::parse::units::HARTREE_TO_KCAL_MOL;
use crate::profile::{
    compute_profile, MemberFacts, MemberProblem, MemberSpec, PointKind, PointSpec, PrintedThermoProblem, ProfileError, ProfileRequest,
    Refusal, Role, BASIS_SENTENCE, OUTPUT_HEAD_MAX_BYTES,
};

const TAIL_611: &str = include_str!("../../../tests/fixtures/xver/opt_freq_water/v611/mayer_tail.out");
const FIXTURE_G_LINE: &str = "Final Gibbs free energy         ...    -76.41517088 Eh";

pub(crate) const OPT: &str = "! wB97X-3c Opt Freq CPCM(DMF)\n%pal nprocs 4 end\n%maxcore 3000";
pub(crate) const OPTTS: &str = "! wB97X-3c OptTS Freq CPCM(DMF)\n%pal nprocs 4 end\n%maxcore 3000";

/// An input text: `header`, an inline `* xyz` block of `elements`.
pub(crate) fn input(header: &str, charge: i64, elements: &[&str]) -> String {
    let mut s = format!("{header}\n* xyz {charge} 1\n");
    for (i, e) in elements.iter().enumerate() {
        s.push_str(&format!("{e}   0.000000   0.000000   {i}.000000\n"));
    }
    s.push_str("*\n");
    s
}

/// A whole `output.out`: ORCA's 6.1.1 banner, then the real fixture tail printing `g_eh` as its G.
pub(crate) fn output_text(g_eh: f64) -> String {
    assert_eq!(TAIL_611.matches(FIXTURE_G_LINE).count(), 1);
    let tail = TAIL_611.replacen(FIXTURE_G_LINE, &format!("Final Gibbs free energy         ...    {g_eh:.8} Eh"), 1);
    format!(
        "\n                                 *****************\n                                 * O   R   C   A *\n                                 *****************\n\n                         Program Version 6.1.1  -  RELEASE   -\n\n{tail}"
    )
}

/// One member as the tests seed it.
pub(crate) struct Seed<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub header: &'a str,
    pub charge: i64,
    pub elements: &'a [&'a str],
    pub g_eh: f64,
    pub imaginary: u32,
    /// Write `output.out` into the job directory (false: the directory exists, the file does not).
    pub output: bool,
}

impl<'a> Seed<'a> {
    pub fn new(id: &'a str, header: &'a str, elements: &'a [&'a str], g_eh: f64, imaginary: u32) -> Seed<'a> {
        Seed { id, title: "a job", header, charge: 0, elements, g_eh, imaginary, output: true }
    }

    /// The job row (status parsed), its results row in `parse_and_store`'s shape (the keys
    /// `get_profile` extracts) and, unless `output` is false, its `output.out` under `root/jobs/<id>/`.
    pub fn insert(&self, conn: &Connection, root: &Path) {
        let dir = root.join("jobs").join(self.id);
        std::fs::create_dir_all(&dir).unwrap();
        if self.output {
            std::fs::write(dir.join("output.out"), output_text(self.g_eh)).unwrap();
        }
        let text = input(self.header, self.charge, self.elements);
        JobRow { title: self.title, input: &text, job_dir: dir.to_str(), ..JobRow::new(self.id) }.insert(conn);
        let data = json!({
            "parser_version": 7,
            "final_geometry": {"elements": self.elements, "xyz_angstrom": self.elements.iter().map(|_| [0.0, 0.0, 0.0]).collect::<Vec<_>>()},
            "frequencies": {"scale_factor": null, "imaginary_count": self.imaginary},
            "thermochemistry": {"temperature_k": 298.15, "free_energy_g_eh": self.g_eh},
            "converged": true,
            "earlier_not_converged": false
        });
        conn.execute(
            "INSERT INTO results (job_id, free_energy_g_eh, imaginary_count, data_json, parser_version) VALUES (?1, ?2, ?3, ?4, 7)",
            params![self.id, self.g_eh, self.imaginary, data.to_string()],
        )
        .unwrap();
    }
}

const WATER: [&str; 3] = ["O", "H", "H"];
const H2: [&str; 2] = ["H", "H"];
pub(crate) const G_A: f64 = -76.41517088;
pub(crate) const G_TS: f64 = -76.38;
pub(crate) const G_H2: f64 = -1.17;

/// Two points, a min and a ts, each a water job plus the same H₂ spectator: `pa`, `pts`, `ph2`.
pub(crate) fn seed_pair(conn: &Connection, root: &Path) {
    Seed { title: "water min", ..Seed::new("pa", OPT, &WATER, G_A, 0) }.insert(conn, root);
    Seed { title: "water ts", ..Seed::new("pts", OPTTS, &WATER, G_TS, 1) }.insert(conn, root);
    Seed { title: "H2 spectator", ..Seed::new("ph2", OPT, &H2, G_H2, 0) }.insert(conn, root);
}

fn solute(job: &str) -> MemberSpec {
    MemberSpec { job_id: job.into(), role: Role::Solute, count: 1 }
}

pub(crate) fn pair_request() -> ProfileRequest {
    ProfileRequest {
        points: vec![
            PointSpec { label: "water + H2".into(), kind: PointKind::Min, members: vec![solute("pa"), solute("ph2")] },
            PointSpec { label: "TS + H2".into(), kind: PointKind::Ts, members: vec![solute("pts"), solute("ph2")] },
        ],
        zero: None,
        solvent_concentration_m: None,
    }
}

/// The pair's request as `get_profile`'s JSON arguments.
pub(crate) fn pair_args() -> Value {
    json!({ "points": [
        { "label": "water + H2", "kind": "min", "members": [{ "job_id": "pa", "role": "solute" }, { "job_id": "ph2", "role": "solute" }] },
        { "label": "TS + H2", "kind": "ts", "members": [{ "job_id": "pts", "role": "solute" }, { "job_id": "ph2", "role": "solute", "count": 1 }] }
    ]})
}

fn state(db: &TestDb) -> DbState {
    DbState(Mutex::new(db.open_another()))
}

/// The served profile of an answer (a refusal or a tool error fails the test).
fn served(r: Result<ProfileAnswer, ToolError>) -> ProfileView {
    match r {
        Ok(ProfileAnswer::Served(v)) => v,
        Ok(ProfileAnswer::Refused(v)) => panic!("expected a profile, got the refusals {:?}", v.refusals),
        Err(e) => panic!("expected a profile, got the tool error {e}"),
    }
}

/// The refusal list of an answer, served as a **result**: `refused` set, `profile` null, every entry
/// present unless `refusals_truncated` (a profile or a tool error fails the test).
fn refused(r: Result<ProfileAnswer, ToolError>) -> RefusedView {
    match r {
        Ok(ProfileAnswer::Refused(v)) => {
            let json: Value = serde_json::to_value(&v).unwrap();
            assert_eq!(json["profile"], Value::Null, "a refusal is never readable as a profile");
            assert!(json.get("points").is_none() && json.get("span").is_none(), "no profile number in a refusal: {json}");
            v
        }
        Ok(ProfileAnswer::Served(_)) => panic!("expected a refusal, got a profile"),
        Err(e) => panic!("expected a refusal result, got the tool error {e}"),
    }
}

/// The entries about `job` (by its id as served).
fn entries_of<'a>(v: &'a RefusedView, job: &str) -> Vec<&'a RefusalEntry> {
    v.refusals.iter().filter(|e| e.job_ids.iter().any(|j| j == job)).collect()
}

// ---------------------------------------------------------------------------------------------
// The reads
// ---------------------------------------------------------------------------------------------

/// The row reader extracts each key path `parse_and_store` writes (`results::ParsedResults`).
#[test]
fn the_rows_carry_every_fact_the_core_needs() {
    let db = TestDb::new("profile-rows");
    seed_pair(&db.conn, &db.dir);
    let rows = member_rows_conn(&db.conn, &["pa", "pts", "ghost"]).unwrap();
    assert_eq!(rows.len(), 2, "a job with no row is absent (the core refuses it as UnknownJob)");
    let a = &rows["pa"];
    let f = &a.facts;
    assert_eq!(f.title.as_deref(), Some("water min"));
    assert_eq!(f.status, Some(JobStatus::Parsed));
    assert_eq!(f.input_content, input(OPT, 0, &WATER));
    assert_eq!((f.free_energy_g_eh, f.imaginary_count), (Some(G_A), Some(0)));
    assert_eq!(f.final_geometry_elements, Some(WATER.iter().map(|e| e.to_string()).collect()));
    assert_eq!((f.converged, f.earlier_not_converged), (Some(true), Some(false)));
    assert_eq!((f.scale_factor, f.temperature_k), (None, Some(298.15)));
    assert_eq!((f.output_head.as_deref(), f.output_tail.as_deref()), (None, None), "no file is read under the lock");
    assert_eq!(a.job_dir.as_deref(), db.dir.join("jobs").join("pa").to_str());
    assert_eq!(rows["pts"].facts.imaginary_count, Some(1));
}

/// Fail closed on what the row cannot establish: an unknown status, a missing results row, a
/// `data_json` that is not JSON, a flag that is not a boolean, a scale factor that is not a number.
#[test]
fn an_unreadable_row_fact_is_none_and_a_strange_scale_factor_is_not_absent() {
    let db = TestDb::new("profile-rows-closed");
    JobRow { status: "parsed", ..JobRow::new("nores") }.insert(&db.conn);
    JobRow::new("badjson").insert(&db.conn);
    db.conn.execute("INSERT INTO results (job_id, free_energy_g_eh, data_json, parser_version) VALUES ('badjson', -1.0, 'not json', 7)", []).unwrap();
    JobRow::new("odd").insert(&db.conn);
    let odd = json!({"converged": "yes", "earlier_not_converged": 2, "frequencies": {"scale_factor": "0.97"}, "thermochemistry": {"temperature_k": "hot"}, "final_geometry": {"elements": "OHH"}});
    db.conn.execute("INSERT INTO results (job_id, data_json, parser_version) VALUES ('odd', ?1, 7)", [odd.to_string()]).unwrap();
    let rows = member_rows_conn(&db.conn, &["nores", "badjson", "odd"]).unwrap();
    let nores = &rows["nores"].facts;
    assert_eq!((nores.free_energy_g_eh, nores.converged, nores.final_geometry_elements.clone()), (None, None, None));
    let bad = &rows["badjson"].facts;
    assert_eq!((bad.free_energy_g_eh, bad.converged, bad.temperature_k), (Some(-1.0), None, None), "invalid JSON reads as absent, not as a failed statement");
    let odd = &rows["odd"].facts;
    assert_eq!((odd.converged, odd.earlier_not_converged, odd.temperature_k, odd.final_geometry_elements.clone()), (None, None, None, None));
    assert!(odd.scale_factor.is_some_and(f64::is_nan), "a text scale factor is NaN (refused), never None (admitted): {:?}", odd.scale_factor);

    db.conn.execute("UPDATE jobs SET status = 'no-such-status' WHERE id = 'odd'", []).unwrap();
    assert_eq!(member_rows_conn(&db.conn, &["odd"]).unwrap()["odd"].facts.status, None, "an unknown status is None");
}

/// The head is a capped forward read and the tail a seek from the end: a 1 MiB file is never read
/// whole (rule #5).
#[test]
fn the_head_and_tail_reads_are_bounded() {
    let db = TestDb::new("profile-bounded");
    let dir = db.dir.join("jobs").join("big");
    std::fs::create_dir_all(&dir).unwrap();
    let big: String = (0..20_000).map(|i| format!("line {i:05} {}\n", "x".repeat(44))).collect();
    std::fs::write(dir.join("output.out"), &big).unwrap();
    assert!(big.len() as u64 > 3 * crate::profile::OUTPUT_TAIL_MAX_BYTES);
    let (head, tail) = output_ends(dir.to_str(), &|| {});
    let (head, tail) = (head.unwrap(), tail.unwrap());
    assert_eq!(head.len() as u64, OUTPUT_HEAD_MAX_BYTES, "[ctl:profile_head_cap] the head is the first {OUTPUT_HEAD_MAX_BYTES} bytes");
    assert!(big.starts_with(&head));
    assert_eq!(tail.len() as u64, crate::profile::OUTPUT_TAIL_MAX_BYTES);
    assert!(big.ends_with(&tail));
    assert_eq!(read_head(&dir.join("output.out"), 10).unwrap(), "line 00000");
}

// ---------------------------------------------------------------------------------------------
// The profile end to end on the scratch database
// ---------------------------------------------------------------------------------------------

#[test]
fn two_qualifying_members_and_a_spectator_give_the_numbers() {
    let db = TestDb::new("profile-numbers");
    seed_pair(&db.conn, &db.dir);
    let v = served(get_profile_with(&state(&db), &pair_request(), &|| {}));
    let dg = (G_TS - G_A) * HARTREE_TO_KCAL_MOL;
    assert_eq!(v.points.len(), 2);
    assert_eq!(v.points[0].dg_kcal, 0.0);
    assert!((v.points[1].dg_1atm_kcal - dg).abs() < 1e-9, "{} vs {dg}", v.points[1].dg_1atm_kcal);
    assert_eq!((v.points[1].dn, v.points[1].corr_1m_kcal, v.points[1].dg_kcal), (0, 0.0, v.points[1].dg_1atm_kcal));
    assert_eq!(v.points[1].g_point_eh, G_TS + G_H2);
    let span = v.span.span.clone().expect("a span");
    assert!((span.span_kcal - dg).abs() < 1e-9);
    assert_eq!((span.tdts.as_str(), span.tdi.as_str()), ("TS + H2", "water + H2"));
    assert!(v.points.iter().all(|p| p.warnings.is_empty()), "{:?}", v.points);
    assert_eq!((v.zero.as_str(), v.basis), ("water + H2", BASIS_SENTENCE));
    assert_eq!(v.method_signature, "CPCM(DMF) WB97X-3C");

    // Each distinct job once; the spectator is referenced by both points.
    let ids: Vec<&str> = v.jobs.iter().map(|j| j.job_id.as_str()).collect();
    assert_eq!(ids, vec!["pa", "ph2", "pts"]);
    assert_eq!((v.points[0].members[1].job_index, v.points[1].members[1].job_index), (1, 1));
    assert_eq!(v.jobs[2].g_eh, G_TS);
    assert_eq!((v.jobs[2].imaginary_count, v.jobs[2].role, v.jobs[2].title.as_deref()), (1, Role::Solute, Some("water ts")));

    // The text table: kcal/mol to 2 decimals.
    assert_eq!(v.table[0], TABLE_HEADER);
    assert_eq!(v.table[1], "water + H2 | min | 0.00 | 0 | 0.00 | 0 | 0.00 | 0.00");
    assert_eq!(v.table[2], format!("TS + H2 | ts | {dg:.2} | 0 | 0.00 | 0 | 0.00 | {dg:.2}"));
    assert!(v.table[3].starts_with(&format!("span {dg:.2} kcal/mol: TDTS TS + H2, TDI water + H2 (linear")), "{}", v.table[3]);

    // Rule #11: every number names its unit, a count or an index; the ADR-032 §4 names end in
    // `_kcal` (kcal/mol), `_l_mol`, `_pa` and `_m` (mol/L), and dn / dn_solv / imaginary_modes /
    // count are counts.
    let json: Value = serde_json::to_value(&v).unwrap();
    assert_eq!((json["refused"].clone(), json.get("profile")), (Value::Null, None), "a served profile: refused null, no profile key");
    let allowed = [
        "dg_1atm_kcal", "corr_1m_kcal", "corr_solv_kcal", "dg_kcal", "span_kcal", "delta_kcal", "rt_kcal", "rt_ln_vm_kcal",
        "rt_ln_s_kcal", "molar_volume_l_mol", "standard_pressure_pa", "solvent_concentration_m", "dn", "dn_solv",
        "imaginary_modes", "count",
    ];
    assert_eq!(unitless_numeric_keys(&json, &allowed), Vec::<String>::new());
}

/// The member rows are read under the lock and the files after it is released: while each
/// `output.out` is read, `DbState` is free (B12's `verify_si_files` pattern).
#[test]
fn the_lock_is_free_while_the_files_are_read() {
    let db = TestDb::new("profile-lock");
    seed_pair(&db.conn, &db.dir);
    let state = state(&db);
    let seen = RefCell::new(Vec::new());
    let observe = || seen.borrow_mut().push(state.0.try_lock().is_ok());
    served(get_profile_with(&state, &pair_request(), &observe));
    let seen = seen.into_inner();
    assert_eq!(seen.len(), 3, "one observation per distinct job's output.out");
    assert!(seen.iter().all(|free| *free), "[ctl:profile_lock_free] DbState was held while output.out was read: {seen:?}");
}

/// An unreadable `output.out` reaches the core as `None`, refused as `NoOutputHead` / `NoOutputTail`
/// — never as an empty string (which would be refused as some other, misleading, problem).
#[test]
fn an_unreadable_output_is_refused_as_not_read() {
    let db = TestDb::new("profile-no-output");
    seed_pair(&db.conn, &db.dir);
    std::fs::remove_file(db.dir.join("jobs").join("pts").join("output.out")).unwrap();
    let (head, tail) = output_ends(db.dir.join("jobs").join("pts").to_str(), &|| {});
    assert_eq!((head, tail), (None, None), "[ctl:profile_tail_none] a missing file is None, not \"\"");
    let v = refused(get_profile_with(&state(&db), &pair_request(), &|| {}));
    assert_eq!((v.refused, v.refusal_count, v.refusals_truncated), (RefusedKind::Profile, 2, false));
    let problems: Vec<&str> = entries_of(&v, "pts").iter().map(|e| e.problem.as_str()).collect();
    assert!(problems.contains(&MemberProblem::NoOutputHead.to_string().as_str()), "{problems:?}");
    assert!(problems.contains(&MemberProblem::NoOutputTail.to_string().as_str()), "[ctl:profile_tail_none] {problems:?}");
    assert!(v.refusals.iter().all(|e| e.point_indices == vec![1] && e.job_ids == vec!["pts"] && e.job_id_count == 1), "{:?}", v.refusals);

    // A directory where the file should be does not read either.
    std::fs::create_dir(db.dir.join("jobs").join("pts").join("output.out")).unwrap();
    assert_eq!(output_ends(db.dir.join("jobs").join("pts").to_str(), &|| {}), (None, None));
}

#[test]
fn a_nonexistent_job_is_refused_as_unknown() {
    let db = TestDb::new("profile-unknown");
    seed_pair(&db.conn, &db.dir);
    let mut req = pair_request();
    req.points[1].members[0].job_id = "ghost".into();
    let v = refused(get_profile_with(&state(&db), &req, &|| {}));
    let ghost = entries_of(&v, "ghost");
    assert_eq!(ghost.len(), 1, "{:?}", v.refusals);
    assert_eq!((ghost[0].point_indices.clone(), ghost[0].problem.clone()), (vec![1], MemberProblem::UnknownJob.to_string()));
}

/// A malformed request is refused before anything is read.
#[test]
fn a_malformed_request_is_refused_before_any_read() {
    let db = TestDb::new("profile-malformed");
    seed_pair(&db.conn, &db.dir);
    let mut req = pair_request();
    req.points.truncate(1);
    let read = RefCell::new(0);
    let v = refused(get_profile_with(&state(&db), &req, &|| *read.borrow_mut() += 1));
    assert_eq!((v.refused, v.refusal_count, v.refusals_truncated), (RefusedKind::Request, 1, false));
    assert_eq!(v.refusals, vec![RefusalEntry { point_indices: vec![], job_ids: vec![], job_id_count: 0, problem: "1 points; a profile has 2 to 40".into() }]);
    assert_eq!(*read.borrow(), 0, "no file read");
}

/// Every over-long job id, label or zero is reported by position — point index, member index or
/// `zero` — and none is quoted; those entries are the whole `refused: "request"` list (`validate`
/// does not run: the one-point request's `PointCount` is absent). NEGATIVE CONTROL
/// (`ctl:profile_echo`): `check_echo_bounds` stops at the first over-long field → red.
#[test]
fn every_over_long_job_id_label_or_zero_is_reported_by_position_never_quoted() {
    let db = TestDb::new("profile-echo");
    seed_pair(&db.conn, &db.dir);
    let long = "A".repeat(10_000);
    let longest_run = |t: &str| t.split(|c| c != 'A').map(str::len).max().unwrap_or(0);
    let mut req = pair_request();
    req.points[0].label = long.clone();
    req.points[1].members[0].job_id = long.clone();
    req.points[1].members[1].job_id = long.clone();
    req.zero = Some(long.clone());
    req.points.push(PointSpec { label: long.clone(), kind: PointKind::Min, members: vec![solute("pa")] });
    let read = RefCell::new(0);
    let v = refused(get_profile_with(&state(&db), &req, &|| *read.borrow_mut() += 1));
    let entry = |indices: Vec<usize>, problem: &str| RefusalEntry { point_indices: indices, job_ids: vec![], job_id_count: 0, problem: problem.into() };
    assert_eq!(
        v.refusals,
        vec![
            entry(vec![0], "a label is 1 to 80 characters"),
            entry(vec![1], "member 0: a job id is at most 200 bytes"),
            entry(vec![1], "member 1: a job id is at most 200 bytes"),
            entry(vec![2], "a label is 1 to 80 characters"),
            entry(vec![], "zero: a label is 1 to 80 characters"),
        ],
        "[ctl:profile_echo] every over-long field, by position"
    );
    assert_eq!((v.refused, v.refusal_count, v.refusals_truncated, *read.borrow()), (RefusedKind::Request, 5, false, 0));
    let text = serde_json::to_string(&v).unwrap();
    assert_eq!(longest_run(&text), 0, "[ctl:profile_echo] nothing of the input is quoted: {text}");

    // A one-point request with one over-long label: only that entry, `validate`'s PointCount absent.
    let mut one = pair_request();
    one.points.truncate(1);
    one.points[0].label = long;
    assert_eq!(check_echo_bounds(&one), vec![entry(vec![0], "a label is 1 to 80 characters")]);
    assert_eq!(refused(get_profile_with(&state(&db), &one, &|| {})).refusals.len(), 1, "validate does not run");
}

/// `get_profile` writes nothing: the row counts, the other connection's `data_version` and the
/// tool connection's `total_changes` are unchanged.
#[test]
fn the_tool_writes_nothing() {
    let db = TestDb::new("profile-read-only");
    seed_pair(&db.conn, &db.dir);
    let counts = |c: &Connection| -> (i64, i64, i64) {
        let n = |t: &str| c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap();
        (n("jobs"), n("results"), c.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap())
    };
    let before = counts(&db.conn);
    let state = state(&db);
    let changes_before = state.0.lock().unwrap().total_changes();
    served(get_profile_with(&state, &pair_request(), &|| {}));
    let mut req = pair_request();
    req.points[1].members[0].job_id = "ghost".into();
    let _ = get_profile_with(&state, &req, &|| {});
    assert_eq!(counts(&db.conn), before, "[ctl:profile_writes_nothing] rows or data_version changed");
    assert_eq!(state.0.lock().unwrap().total_changes(), changes_before, "[ctl:profile_writes_nothing] the tool's connection wrote");
}

/// A refused profile is a result listing every refusal — nine here, far over 600 bytes — each entry
/// whole, its job apart from its reason.
#[test]
fn a_refusal_lists_every_problem_as_a_result() {
    let db = TestDb::new("profile-refusals");
    seed_pair(&db.conn, &db.dir);
    db.conn.execute("UPDATE results SET imaginary_count = NULL, free_energy_g_eh = NULL", []).unwrap();
    db.conn.execute("UPDATE jobs SET status = 'completed'", []).unwrap();
    let v = refused(get_profile_with(&state(&db), &pair_request(), &|| {}));
    assert_eq!((v.refused, v.refusal_count, v.refusals.len(), v.refusals_truncated), (RefusedKind::Profile, 9, 9, false));
    assert!(size_of(&v) > REFUSAL_MAX_BYTES, "{} bytes", size_of(&v));
    let status = MemberProblem::Status(Some("completed".into())).to_string();
    for (job, points) in [("pa", vec![0]), ("ph2", vec![0, 1]), ("pts", vec![1])] {
        let problems: Vec<&str> = entries_of(&v, job).iter().map(|e| e.problem.as_str()).collect();
        assert_eq!(
            problems,
            vec![status.as_str(), &MemberProblem::MissingFreeEnergy.to_string(), &MemberProblem::MissingImaginaryCount.to_string()],
            "{job}"
        );
        assert!(entries_of(&v, job).iter().all(|e| e.point_indices == points), "{job}: {:?}", v.refusals);
    }
}

// ---------------------------------------------------------------------------------------------
// Size (ADR-032 §4): titles clipped, the cap checked, never cut
// ---------------------------------------------------------------------------------------------

/// In-memory facts for `seed`, as `get_profile` would read them (no database).
fn facts_of(seed: &Seed) -> MemberFacts {
    let text = output_text(seed.g_eh);
    MemberFacts {
        title: Some(seed.title.to_string()),
        status: Some(JobStatus::Parsed),
        input_content: input(seed.header, seed.charge, seed.elements),
        free_energy_g_eh: Some(seed.g_eh),
        imaginary_count: Some(seed.imaginary),
        final_geometry_elements: Some(seed.elements.iter().map(|e| e.to_string()).collect()),
        converged: Some(true),
        earlier_not_converged: Some(false),
        scale_factor: None,
        temperature_k: Some(298.15),
        output_head: Some(text.clone()),
        output_tail: Some(text),
    }
}

/// A title of 70 two-byte characters (140 bytes) with quotes and backslashes that escape.
fn long_title(i: usize) -> String {
    format!("\"{i:03}\\{}", "ж".repeat(70))
}

/// An 80-character ASCII label (80 bytes), `i` making it unique.
fn long_label(i: usize) -> String {
    format!("{i:03}{}", "a".repeat(77))
}

/// An 80-character label of 4-byte characters (311 bytes), `i` making it unique.
fn wide_label(i: usize) -> String {
    format!("{i:03}{}", "𝔸".repeat(77))
}

const ISOMER: [&str; 6] = ["C", "H", "H", "H", "H", "O"];

/// A profile's members as owned data: (job id, title, elements, G in Eh, imaginary modes).
pub(crate) struct Shape {
    pub members: Vec<(String, String, &'static [&'static str], f64, u32)>,
    pub request: ProfileRequest,
}

impl Shape {
    fn facts(&self) -> HashMap<String, MemberFacts> {
        self.members
            .iter()
            .map(|(id, title, els, g, imag)| (id.clone(), facts_of(&Seed { title, ..Seed::new(id, OPT, els, *g, *imag) })))
            .collect()
    }

    /// Every member seeded on the scratch database, its `output.out` under `root`; returns the
    /// request as `get_profile`'s JSON arguments.
    pub(crate) fn seed(&self, conn: &Connection, root: &Path) -> Value {
        for (id, title, els, g, imag) in &self.members {
            Seed { title, ..Seed::new(id, OPT, els, *g, *imag) }.insert(conn, root);
        }
        serde_json::to_value(&self.request).unwrap()
    }
}

/// The research's shape at the §1 limits: 40 points of 3 members — an isomer of its own (40 distinct
/// jobs, each with a different G, so no point ties), a solvent molecule and a spectator shared by
/// every point — with 140-byte titles (clipped to 60), 80-character ASCII labels and every warning a point can
/// carry (each `min` with an imaginary mode, each `ts` with none and no OptTS member), 36-character
/// ids.
pub(crate) fn research_shape_at_the_limits() -> Shape {
    let mut members = Vec::new();
    let mut points = Vec::new();
    for i in 0..40 {
        let id = id36(&format!("iso{i:02}"));
        let g = -115.0 + 0.0015 * ((i * 7919) % 40) as f64;
        let kind = if i % 2 == 0 { PointKind::Min } else { PointKind::Ts };
        members.push((id.clone(), long_title(i), &ISOMER[..], g, u32::from(kind == PointKind::Min)));
        let spect = MemberSpec { job_id: id36("spectator"), role: Role::Solute, count: 4 };
        let solv = MemberSpec { job_id: id36("solvent"), role: Role::Solvent, count: 1 };
        points.push(PointSpec { label: long_label(i), kind, members: vec![solute(&id), solv, spect] });
    }
    members.push((id36("spectator"), long_title(40), &H2[..], G_H2, 0));
    members.push((id36("solvent"), long_title(41), &WATER[..], G_A, 0));
    Shape { members, request: ProfileRequest { points, zero: None, solvent_concentration_m: Some(55.5) } }
}

/// The research's shape at the limits fits the cap with all 40 points (measured 37,866 bytes with
/// `refused: null`), every title clipped to 60 bytes. NEGATIVE CONTROLS: titles not clipped → over the
/// cap (`ctl:profile_title_clip`); a render that drops points to fit (`ctl:render_drops_points`) → red.
#[test]
fn a_research_shaped_profile_at_the_limits_fits() {
    let shape = research_shape_at_the_limits();
    let p = compute_profile(&shape.request, &shape.facts()).expect("qualifies");
    assert!(
        p.points.iter().all(|r| r.warnings.len() == if r.kind == PointKind::Ts { 2 } else { 1 }),
        "every warning a point can carry: a ts both, a min its one"
    );
    let v = render(&p);
    assert_eq!(v.points.len(), 40, "[ctl:render_drops_points] every point is served");
    assert_eq!(v.jobs.len(), 42);
    assert!(
        v.jobs.iter().all(|j| j.title_truncated && j.title.as_ref().is_some_and(|t| serde_json::to_string(t).unwrap().len() - 2 <= TITLE_MAX_BYTES)),
        "[ctl:profile_title_clip] every 140-byte title is clipped to {TITLE_MAX_BYTES} serialised bytes"
    );
    eprintln!("research shape at the limits: {} bytes", size_of(&v));
    assert_fits(&v, "[ctl:profile_title_clip] get_profile, 40 points × 3 members, 42 jobs");
}

/// The same shape with 80-character labels of 4-byte characters (311 bytes each, quoted by the point,
/// the table and the span) is over the cap (measured 66,726 bytes): `get_profile` refuses it with its
/// size, never serves it cut. NEGATIVE CONTROLS: `get_profile_with` returns the view without
/// `within_cap` (`ctl:profile_cap`), or a render that drops points to fit (`ctl:render_drops_points`)
/// → served → red.
#[test]
fn a_profile_over_the_cap_is_refused_with_its_size_never_cut() {
    let db = TestDb::new("profile-cap");
    let mut shape = research_shape_at_the_limits();
    for (i, p) in shape.request.points.iter_mut().enumerate() {
        p.label = wide_label(i);
    }
    shape.seed(&db.conn, &db.dir);
    let served = get_profile_with(&state(&db), &shape.request, &|| {});
    let Err(ToolError::TooLarge { bytes, cap: RESULT_CAP_BYTES }) = served else {
        panic!(
            "[ctl:profile_cap] [ctl:render_drops_points] over the cap is refused with the size: {:?}",
            served.as_ref().map(|a| matches!(a, ProfileAnswer::Served(_)))
        )
    };
    eprintln!("research shape, 4-byte labels: {bytes} bytes");
    assert!(bytes > RESULT_CAP_BYTES);
    assert_eq!(bytes, size_of(&render(&compute_profile(&shape.request, &shape.facts()).expect("qualifies"))), "the size is the rendered answer's");
}

/// The §1 limits at their worst — 40 points × 8 members, every member a distinct job (320), 4-byte
/// labels, every warning — measure 133,891 bytes: over the cap, so `get_profile` refuses them with the
/// size, a `TooLarge` tool error (ADR-032 Part B amendment, item 1). Tested on `get_profile_with`
/// itself: through `call_tool`, `served_text` would refuse it anyway. NEGATIVE CONTROLS: `within_cap`
/// dropped from `get_profile_with` (`ctl:core_cap`), or a render that drops points to fit
/// (`ctl:render_drops_points`) → `Ok` → red.
#[test]
fn the_limits_at_their_worst_are_over_the_cap() {
    let db = TestDb::new("profile-worst");
    let titles: Vec<String> = (0..320).map(long_title).collect();
    let mut facts = HashMap::new();
    let mut points = Vec::new();
    for i in 0..40 {
        let mut members = Vec::new();
        for k in 0..8 {
            let id = id36(&format!("j{i:02}m{k}"));
            let g = -76.0 - 0.001 * i as f64 - 0.0001 * k as f64;
            let seed = Seed { title: &titles[i * 8 + k], ..Seed::new(&id, OPT, &WATER, g, 1) };
            seed.insert(&db.conn, &db.dir);
            facts.insert(id.clone(), facts_of(&seed));
            members.push(MemberSpec { job_id: id, role: Role::Solute, count: 4 });
        }
        points.push(PointSpec { label: wide_label(i), kind: if i % 2 == 0 { PointKind::Min } else { PointKind::Ts }, members });
    }
    let req = ProfileRequest { points, zero: None, solvent_concentration_m: None };
    let answer = get_profile_with(&state(&db), &req, &|| {});
    let Err(ToolError::TooLarge { bytes, cap: RESULT_CAP_BYTES }) = answer else {
        panic!(
            "[ctl:core_cap] [ctl:render_drops_points] the worst case is TooLarge with its size: {:?}",
            answer.as_ref().map(|a| matches!(a, ProfileAnswer::Served(_)))
        )
    };
    eprintln!("40 × 8 distinct worst case: {bytes} bytes");
    assert!(bytes > RESULT_CAP_BYTES, "this case is over the cap ({bytes} bytes)");
    assert_eq!(bytes, size_of(&render(&compute_profile(&req, &facts).expect("qualifies"))), "the size is the rendered answer's");
}

// ---------------------------------------------------------------------------------------------
// The refusal list (ADR-032 Part B amendment): a result, entries whole, identity apart from reason
// ---------------------------------------------------------------------------------------------

/// `n` filler entries of about `bytes` serialised bytes each (a problem of `p`s, one index, one id).
fn fillers(n: usize, bytes: usize) -> Vec<RefusalEntry> {
    (0..n).map(|i| RefusalEntry::new(vec![i % 40], &["job"], &"p".repeat(bytes.min(REFUSAL_MAX_BYTES)))).collect()
}

/// The list is cut at an entry boundary, maximally, measured on the envelope actually served: whole
/// entries in the core's order, `refusals_truncated` set, the full `refusal_count`, and the next entry
/// (with its final flag) would not have fitted. A list that fits exactly with `refusals_truncated:
/// false` is served whole. NEGATIVE CONTROL (`ctl:refusal_cut`): the last entry cut mid-way to fill
/// the cap, the flag left false, or a fixed count of entries → red.
#[test]
fn the_refusal_list_is_cut_whole_and_maximally_at_the_cap() {
    let ids: Vec<String> = (0..9).map(|k| id36(&format!("cut{k}"))).collect();
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let entries: Vec<RefusalEntry> = (0..300)
        .map(|i| RefusalEntry::new((0..i % 41).collect(), &id_refs[..i % 9], &"ж\"".repeat((37 * i) % 200 + 1)))
        .collect();
    let v = refused_view(RefusedKind::Profile, entries.clone()).unwrap();
    let k = v.refusals.len();
    assert!(k >= 1 && k < entries.len(), "{k} of {}", entries.len());
    assert_eq!(v.refusals, entries[..k].to_vec(), "[ctl:refusal_cut] whole entries, in the core's order");
    assert_eq!((v.refusal_count, v.refusals_truncated), (300, true), "[ctl:refusal_cut] the flag and the full count");
    assert!(size_of(&v) <= RESULT_CAP_BYTES, "{} bytes", size_of(&v));
    let next = RefusedView { refusals: entries[..k + 1].to_vec(), refusals_truncated: k + 1 < entries.len(), ..v.clone() };
    assert!(size_of(&next) > RESULT_CAP_BYTES, "[ctl:refusal_cut] not maximal: {} entries + the next = {} bytes", k, size_of(&next));
    eprintln!("refusal list: {k} of 300 entries, {} bytes served; with the next, {} bytes", size_of(&v), size_of(&next));

    // Exactly the cap with `refusals_truncated: false`: served whole.
    // Fillers of ~370 bytes until 228..=599 bytes remain, then one entry padded to land on the cap.
    let mut exact = fillers(1, 300);
    while size_of(&refused_view(RefusedKind::Request, exact.clone()).unwrap()) + 600 < RESULT_CAP_BYTES {
        exact.extend(fillers(1, 300));
    }
    let whole = |e: &[RefusalEntry]| RefusedView {
        refused: RefusedKind::Request,
        profile: (),
        refusal_count: e.len(),
        refusals: e.to_vec(),
        refusals_truncated: false,
    };
    let room = RESULT_CAP_BYTES - size_of(&whole(&exact)) - 1;
    let last = RefusalEntry::new(vec![0], &["job"], "p");
    let pad = room - size_of(&last) + 1;
    exact.push(RefusalEntry::new(vec![0], &["job"], &"p".repeat(pad)));
    assert_eq!(size_of(&whole(&exact)), RESULT_CAP_BYTES, "the construction lands on the cap");
    let v = refused_view(RefusedKind::Request, exact.clone()).unwrap();
    assert_eq!((v.refusals.len(), v.refusals_truncated), (exact.len(), false), "[ctl:refusal_cut] a list at the cap is served whole");
    // One more entry: the same entries now carry `true` (one byte shorter than `false`), so they all
    // still fit and only the new one is left out.
    exact.push(RefusalEntry::new(vec![1], &["job"], "q"));
    let v = refused_view(RefusedKind::Request, exact.clone()).unwrap();
    assert_eq!((v.refusals.len(), v.refusals_truncated, v.refusal_count), (exact.len() - 1, true, exact.len()), "[ctl:refusal_cut]");
}

/// One entry stays within [`REFUSAL_ENTRY_MAX_BYTES`] however pathological the refusal: a reference
/// frequency printed a thousand times, a solvent formula refusal over 320 jobs, two 1,000-byte
/// signatures, ids of 200 `"` (400 serialised bytes before `echo`). The bound itself is measured on
/// the worst entry its shape allows. NEGATIVE CONTROLS: the per-entry `problem` clip or the 8-id cap
/// removed (`ctl:refusal_entry_bound`); `MixedMethod`'s signatures not cut to 280 bytes, so the
/// 600-byte cut loses the reference's (`ctl:signature_clip`) → red.
#[test]
fn a_pathological_entry_stays_within_its_bound() {
    let quote_id = "\"".repeat(200);
    let labels: Vec<String> = (0..40).map(long_label).collect();
    let req = ProfileRequest {
        points: labels.iter().map(|l| PointSpec { label: l.clone(), kind: PointKind::Min, members: vec![solute("x")] }).collect(),
        zero: None,
        solvent_concentration_m: None,
    };
    let found: Vec<String> = (0..1000).map(|i| format!("{i}.0 cm-1 \"\\")).collect();
    let refusals = vec![
        Refusal::Member {
            points: labels.clone(),
            job_id: quote_id.clone(),
            problem: MemberProblem::PrintedThermo(PrintedThermoProblem::ReferenceFrequency { found }),
        },
        Refusal::SolventFormulas { formulas: (0..320).map(|i| (quote_id.clone(), format!("C{i}H2O"))).collect() },
        Refusal::MixedMethod {
            point: labels[0].clone(),
            job_id: quote_id.clone(),
            signature: "\"".repeat(1000),
            reference_point: labels[39].clone(),
            reference_job_id: quote_id.clone(),
            reference_signature: "\\".repeat(1000),
        },
    ];
    let v = match refusal_of(ProfileError::Refused(refusals), &req).unwrap() {
        ProfileAnswer::Refused(v) => v,
        other => panic!("{other:?}"),
    };
    assert_eq!(v.refusals.len(), 3, "[ctl:refusal_entry_bound] all three entries fit the list: {:?}", v.refusals.iter().map(size_of).collect::<Vec<_>>());
    for e in &v.refusals {
        eprintln!("pathological entry: {} bytes", size_of(e));
        assert!(size_of(e) <= REFUSAL_ENTRY_MAX_BYTES, "[ctl:refusal_entry_bound] {} bytes", size_of(e));
        assert!(e.job_ids.len() <= REFUSAL_JOB_IDS_MAX, "[ctl:refusal_entry_bound] {} ids", e.job_ids.len());
    }
    assert_eq!((v.refusals[1].job_ids.len(), v.refusals[1].job_id_count), (REFUSAL_JOB_IDS_MAX, 320));
    assert_eq!(v.refusals[0].point_indices, (0..40).collect::<Vec<_>>());
    assert_eq!((v.refusals[2].point_indices.clone(), v.refusals[2].job_id_count), (vec![0, 39], 2));
    // Both signatures survive: the reason ends with the reference's closing backtick.
    assert!(v.refusals[2].problem.contains("differs from the reference's") && v.refusals[2].problem.ends_with('`'), "[ctl:signature_clip] {}", v.refusals[2].problem);

    // The bound: the worst entry the shape allows — 40 indices, 8 ids and a problem each cut to fill
    // its budget exactly (ASCII lands on it; an escape may stop a byte or two short).
    let long_id = "i".repeat(1000);
    let worst = RefusalEntry::new((0..40).collect(), &vec![long_id.as_str(); 8], &"p".repeat(10_000));
    eprintln!("worst entry: {} bytes (bound {REFUSAL_ENTRY_MAX_BYTES})", size_of(&worst));
    assert!(size_of(&worst) <= REFUSAL_ENTRY_MAX_BYTES, "[ctl:refusal_entry_bound] {} bytes", size_of(&worst));
}

/// A job id is echoed into `job_ids`: a 200-byte id of `"` (a valid id, 400 serialised bytes) that
/// names no job is an `UnknownJob` entry whose id is cut to `ECHO_MAX_BYTES`. NEGATIVE CONTROL
/// (`ctl:refusal_echo`): `echo` removed from the entry's `job_ids` → red.
#[test]
fn a_refusal_echoes_its_job_ids() {
    let db = TestDb::new("profile-refusal-echo");
    seed_pair(&db.conn, &db.dir);
    let quote_id = "\"".repeat(ECHO_MAX_BYTES);
    let mut req = pair_request();
    req.points[1].members[0].job_id = quote_id.clone();
    let v = refused(get_profile_with(&state(&db), &req, &|| {}));
    let unknown: Vec<&RefusalEntry> = v.refusals.iter().filter(|e| e.problem == MemberProblem::UnknownJob.to_string()).collect();
    assert_eq!(unknown.len(), 1, "{:?}", v.refusals);
    let served = serde_json::to_string(&unknown[0].job_ids[0]).unwrap().len() - 2;
    assert!(served <= ECHO_MAX_BYTES, "[ctl:refusal_echo] the id takes {served} serialised bytes");
    assert_eq!((unknown[0].point_indices.clone(), unknown[0].job_id_count), (vec![1], 1));
}

/// A member refusal's `problem` is its `MemberProblem` alone, whatever its labels: a spectator in all
/// 40 points of 80-character labels (3,360 bytes of quoted labels in the core's Display) keeps its
/// reason, its points in `point_indices`. NEGATIVE CONTROL (`ctl:reason_alone`): `problem` built from
/// the `Refusal` Display (labels first) → the 600-byte cut leaves no reason → red.
#[test]
fn a_member_refusal_keeps_its_reason_whatever_its_labels() {
    let db = TestDb::new("profile-reason-alone");
    let shape = research_shape_at_the_limits();
    shape.seed(&db.conn, &db.dir);
    let spectator = id36("spectator");
    db.conn
        .execute("UPDATE results SET data_json = json_set(data_json, '$.converged', json('false')) WHERE job_id = ?1", [&spectator])
        .unwrap();
    let v = refused(get_profile_with(&state(&db), &shape.request, &|| {}));
    let mine = entries_of(&v, &spectator);
    assert_eq!(mine.len(), 1, "{:?}", v.refusals);
    assert_eq!(mine[0].problem, MemberProblem::NotConverged(Some(false)).to_string(), "[ctl:reason_alone]");
    assert_eq!(mine[0].point_indices, (0..40).collect::<Vec<_>>());
    assert!(!mine[0].problem.contains(&shape.request.points[0].label), "[ctl:reason_alone] no label quoted");
}

/// A request problem names the point where it was found and is never mapped back from a label: a
/// thousand points with one label give a thousand entries of at most two indices (the schema's 40 is
/// advisory). NEGATIVE CONTROL (`ctl:label_not_mapped_back`): `DuplicateLabel` mapped to every point
/// with that label → an entry of 1,000 indices → red.
#[test]
fn a_repeated_label_names_at_most_two_points() {
    let db = TestDb::new("profile-dup-labels");
    seed_pair(&db.conn, &db.dir);
    let req = ProfileRequest {
        points: (0..1000).map(|_| PointSpec { label: "dup".into(), kind: PointKind::Min, members: vec![solute("pa")] }).collect(),
        zero: None,
        solvent_concentration_m: None,
    };
    let v = refused(get_profile_with(&state(&db), &req, &|| {}));
    assert_eq!((v.refused, v.refusal_count, v.refusals_truncated), (RefusedKind::Request, 1000, true));
    assert!(v.refusals.iter().all(|e| e.point_indices.len() <= 2), "[ctl:label_not_mapped_back] {:?}", v.refusals.iter().map(|e| e.point_indices.len()).max());
    assert_eq!(v.refusals[0].problem, "1000 points; a profile has 2 to 40");
    assert_eq!(v.refusals[1].point_indices, vec![1, 0], "[ctl:label_not_mapped_back] the repeat, then its first occurrence");
    assert!(size_of(&v) <= RESULT_CAP_BYTES);
}

/// A request problem's `problem` is the core's reason alone — no label, zero or job id: labels of 80
/// × U+0001, a 200-byte U+0001 job id (`JobId`, its id not carried), a 200-byte `"` id with `count: 9`
/// (`Count`, its id in `job_ids` through `echo`) and an unknown zero of U+0002. NEGATIVE CONTROL
/// (`ctl:request_reason_alone`): `JobId` carrying `ident`'s message again (which quotes the id) → the
/// entry quotes a run of the input → red.
#[test]
fn a_request_problem_quotes_no_label_zero_or_id() {
    let db = TestDb::new("profile-request-reason");
    seed_pair(&db.conn, &db.dir);
    let ctrl = "\u{1}".repeat(80);
    let quote_id = "\"".repeat(200);
    let req = ProfileRequest {
        points: vec![
            PointSpec {
                label: ctrl.clone(),
                kind: PointKind::Min,
                members: vec![
                    MemberSpec { job_id: "\u{1}".repeat(200), role: Role::Solute, count: 1 },
                    MemberSpec { job_id: quote_id.clone(), role: Role::Solute, count: 9 },
                ],
            },
            PointSpec { label: ctrl, kind: PointKind::Ts, members: vec![solute("pa")] },
        ],
        zero: Some("\u{2}".repeat(80)),
        solvent_concentration_m: None,
    };
    let v = refused(get_profile_with(&state(&db), &req, &|| {}));
    let shape: Vec<(Vec<usize>, &str, usize)> = v.refusals.iter().map(|e| (e.point_indices.clone(), e.problem.as_str(), e.job_id_count)).collect();
    assert_eq!(
        shape,
        vec![
            (vec![0], "member 0: a job id is printable ASCII with no space and no `/`", 0),
            (vec![0], "count 9; a count is 1 to 4", 1),
            (vec![1, 0], "the label repeats an earlier point's; labels are unique", 0),
            (vec![], "the zero is not a point label", 0),
        ],
        "[ctl:request_reason_alone] each entry's reason, whole"
    );
    for e in &v.refusals {
        assert!(!e.problem.contains(['\u{1}', '\u{2}', '"']), "[ctl:request_reason_alone] the problem quotes the input: {:?}", e.problem);
    }
    assert_eq!(v.refusals[1].job_ids, vec![super::echo(&quote_id)]);
}

// ---------------------------------------------------------------------------------------------
// The reproduction gate (ADR-032 §6): `get_profile` over a scratch copy of a real database
// ---------------------------------------------------------------------------------------------

/// The env var naming the scratch database copy (a file named `orcastudio.db`).
const GATE_DB_ENV: &str = "ORCASTUDIO_PROFILE_DB_COPY";
/// The env var naming a JSON file holding `get_profile`'s arguments.
const GATE_REQUEST_ENV: &str = "ORCASTUDIO_PROFILE_REQUEST";

/// Where the app's live database directory may be spelled, built from strings only (no filesystem
/// access): `dirs::data_dir()/orcastudio` (what `lib.rs` opens; it honours `XDG_DATA_HOME`) and
/// `$HOME/.local/share/orcastudio`.
fn live_data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(d) = dirs::data_dir() {
        out.push(lexical_absolute(&d.join("orcastudio")));
    }
    if let Some(h) = dirs::home_dir() {
        out.push(lexical_absolute(&h.join(".local").join("share").join("orcastudio")));
    }
    out
}

/// `path` made absolute against the working directory and folded lexically (`.` dropped, `..` pops
/// a component). Touches no file: it only reads the process's working directory for a relative path.
fn lexical_absolute(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Why the gate refuses `db` as its database: it lies (lexically, component-wise) under one of the
/// `live` directories. `None` = not under any. Pure; touches no file — it runs **before** anything is
/// opened or even stat'ed.
fn live_db_refusal(db: &Path, live: &[PathBuf]) -> Option<String> {
    let db = lexical_absolute(db);
    live.iter().find(|l| db.starts_with(l)).map(|l| {
        format!(
            "{GATE_DB_ENV}={} lies under the live data directory {}: the gate runs only on a scratch copy",
            db.display(),
            l.display()
        )
    })
}

/// The guard refuses a path under the live data directory before touching it, whatever its
/// spelling (`..` included), and passes a scratch path and a sibling whose name merely starts with
/// `orcastudio`. The paths are strings only: nothing here opens or stats them. NEGATIVE CONTROL
/// (`ctl:gate_live_path`): `live_db_refusal` returning `None` (the `starts_with` dropped) → the live
/// path is passed → red.
#[test]
fn the_gate_refuses_a_database_under_the_live_data_directory() {
    let live = vec![PathBuf::from("/home/u/.local/share/orcastudio")];
    for path in [
        "/home/u/.local/share/orcastudio/orcastudio.db",
        "/home/u/.local/share/orcastudio/backup/orcastudio.db",
        "/tmp/scratch/../../home/u/.local/share/./orcastudio/orcastudio.db",
    ] {
        assert!(live_db_refusal(Path::new(path), &live).is_some(), "[ctl:gate_live_path] {path} is passed");
    }
    for path in ["/tmp/scratch/orcastudio.db", "/home/u/.local/share/orcastudio-gate/orcastudio.db", "/home/u/.local/share/orcastudio/../gate/orcastudio.db"] {
        assert_eq!(live_db_refusal(Path::new(path), &live), None, "{path} is a scratch path");
    }
    // The real spellings: this user's `~/.local/share/orcastudio/orcastudio.db`, built as a string.
    let home = dirs::home_dir().expect("a home directory");
    let real = home.join(".local/share/orcastudio/orcastudio.db");
    assert!(live_db_refusal(&real, &live_data_dirs()).is_some(), "[ctl:gate_live_path] {}", real.display());
}

/// The reproduction gate's harness (ADR-032 §6; the app has no data-dir override): `get_profile`
/// over a **scratch copy** of a real database, its served answer or refusal list printed for Anton.
/// It asserts nothing about the chemistry — the gate is Anton's. It refuses (panics, before anything
/// is opened) when either env var is unset or the database path lies under the live data directory
/// (lexically first, then through symlinks), and it refuses a path that is not a file named
/// `orcastudio.db`. The copy is opened the way `lib.rs` opens the live one (`db::init_db` on its
/// directory, which migrates — fine on a copy) and wrapped in `DbState`. Run (`wiki/modules/profile.md`):
/// `ORCASTUDIO_PROFILE_DB_COPY=/scratch/gate/orcastudio.db ORCASTUDIO_PROFILE_REQUEST=/scratch/gate/request.json
/// cargo test reproduction_gate -- --ignored --nocapture`.
#[test]
#[ignore = "the reproduction gate: needs ORCASTUDIO_PROFILE_DB_COPY (a scratch orcastudio.db copy) and ORCASTUDIO_PROFILE_REQUEST (get_profile's arguments, JSON)"]
fn reproduction_gate_get_profile_on_a_db_copy() {
    let (Some(db), Some(request)) = (std::env::var_os(GATE_DB_ENV), std::env::var_os(GATE_REQUEST_ENV)) else {
        panic!("set {GATE_DB_ENV} to a scratch copy of orcastudio.db and {GATE_REQUEST_ENV} to a JSON file of get_profile's arguments");
    };
    let db = PathBuf::from(db);
    let live = live_data_dirs();
    // Lexically, before the path is touched at all.
    if let Some(why) = live_db_refusal(&db, &live) {
        panic!("{why}");
    }
    // Through symlinks: the resolved path against the live spellings and their resolved parents.
    let canonical = std::fs::canonicalize(&db).unwrap_or_else(|e| panic!("{GATE_DB_ENV}={}: {e}", db.display()));
    let mut resolved_live = live.clone();
    resolved_live.extend(live.iter().filter_map(|l| Some(std::fs::canonicalize(l.parent()?).ok()?.join("orcastudio"))));
    if let Some(why) = live_db_refusal(&canonical, &resolved_live) {
        panic!("{why}");
    }
    assert!(std::fs::metadata(&canonical).is_ok_and(|m| m.is_file()), "{GATE_DB_ENV}={}: not a file", canonical.display());
    let (Some(dir), Some("orcastudio.db")) = (canonical.parent(), canonical.file_name().and_then(|n| n.to_str())) else {
        panic!("{GATE_DB_ENV}={}: the copy must be named orcastudio.db (db::init_db opens <dir>/orcastudio.db)", canonical.display());
    };

    let text = std::fs::read_to_string(&request).unwrap_or_else(|e| panic!("{GATE_REQUEST_ENV}: {e}"));
    let args: crate::mcp::server::read_tools::ProfileArgs =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{GATE_REQUEST_ENV}: not get_profile's arguments: {e}"));
    let state = DbState(Mutex::new(crate::db::init_db(dir).expect("open and migrate the copy")));
    eprintln!("reproduction gate: get_profile over {}", canonical.display());
    match get_profile_with(&state, &args.into_request(), &|| {}) {
        Ok(answer) => println!("{}", serde_json::to_string_pretty(&answer).expect("the answer serialises")),
        Err(e) => println!("tool error: {e}"),
    }
}
