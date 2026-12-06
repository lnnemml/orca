//! Tests for the re-parse of existing jobs (W1-P Part B). Every database is a fresh temp-dir
//! `init_db`; every job dir is a temp copy of checked-in fixtures (a parse may write into it).

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::*;
use crate::error::AppError;
use crate::commands::jobs::{create_job_conn, finalize_job_conn, get_job_conn, set_job_dir_conn, set_job_parse_error_conn};
use crate::local_backend::parse_results_after_completion;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// A fresh database in its own temp dir (never the real one).
fn test_db(tag: &str) -> (Connection, PathBuf) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("orcastudio-reparse-{tag}-{}-{n}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let conn = crate::db::init_db(&dir).expect("init_db");
    (conn, dir)
}

/// A `completed` job whose dir (under `root`) holds `files` copied as `(fixture, name)`.
fn completed_job(conn: &Connection, root: &Path, title: &str, input: &str, files: &[(&str, &str)]) -> String {
    let job = create_job_conn(conn, title, input, None, None).unwrap();
    let dir = root.join(format!("job-{}", job.id));
    std::fs::create_dir_all(&dir).unwrap();
    for (from, to) in files {
        std::fs::copy(fixtures().join(from), dir.join(to)).unwrap();
    }
    set_job_dir_conn(conn, &job.id, dir.to_str().unwrap()).unwrap();
    finalize_job_conn(conn, &job.id, JobStatus::Completed, None).unwrap();
    job.id
}

fn ethane_input() -> String {
    std::fs::read_to_string(fixtures().join("property_optfreq_ethane.input.inp")).unwrap()
}

const ETHANE: &[(&str, &str)] = &[("property_optfreq_ethane.property.txt", "input.property.txt")];
const SOLVATOR: &[(&str, &str)] = &[("solvator/input.property.txt", "input.property.txt")];
const POTASSIUM: &[(&str, &str)] = &[
    ("single_atom_k/input.property.txt", "input.property.txt"),
    ("single_atom_k/input.hess", "input.hess"),
];

/// A `parsed` ethane job whose results row is stamped as written by parser v6 (the stale state).
fn stale_parsed_ethane(conn: &Connection, root: &Path) -> String {
    let id = completed_job(conn, root, "ethane v6", &ethane_input(), ETHANE);
    assert_eq!(parse_results_after_completion(conn, &id), JobStatus::Parsed);
    conn.execute("UPDATE results SET parser_version = 6 WHERE job_id = ?1", [&id]).unwrap();
    id
}

/// A `completed` job carrying the error the v6 parser recorded for it.
fn completed_with_old_error(conn: &Connection, root: &Path, title: &str, input: &str, files: &[(&str, &str)], err: &str) -> String {
    let id = completed_job(conn, root, title, input, files);
    set_job_parse_error_conn(conn, &id, &results_parse_failed_message(err)).unwrap();
    id
}

fn solvator_input() -> String {
    std::fs::read_to_string(fixtures().join("solvator/input.inp")).unwrap()
}
fn potassium_input() -> String {
    std::fs::read_to_string(fixtures().join("single_atom_k/input.inp")).unwrap()
}

/// The results row as stored: (data_json, parser_version), or `None`.
fn results_row(conn: &Connection, id: &str) -> Option<(String, u32)> {
    conn.query_row("SELECT data_json, parser_version FROM results WHERE job_id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .ok()
}

/// Every jobs + results row, as text — the "nothing changed" comparison.
fn snapshot(conn: &Connection) -> Vec<String> {
    let mut out = Vec::new();
    for sql in [
        "SELECT id, status, coalesce(error_message,''), coalesce(energy,'') FROM jobs ORDER BY id",
        "SELECT job_id, parser_version, data_json, parsed_at FROM results ORDER BY job_id",
    ] {
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt
            .query_map([], |r| {
                let n = r.as_ref().column_count();
                Ok((0..n).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>().join("|"))
            })
            .unwrap();
        out.extend(rows.map(Result::unwrap));
    }
    out
}

/// The five cases of the brief in one database, plus two jobs that must NOT be listed.
struct World {
    conn: Connection,
    root: PathBuf,
    stale_ok: String,
    solvator: String,
    potassium: String,
    missing_dir: String,
    parsed_now_fails: String,
    failed_calc: String,
    other_error: String,
}

fn world(tag: &str) -> World {
    let (conn, root) = test_db(tag);
    // (1) a stale parsed job that re-parses fine.
    let stale_ok = stale_parsed_ethane(&conn, &root);
    // (2) SOLVATOR with the old 27-vs-75 parse failure (measured message, Part A).
    let solvator = completed_with_old_error(&conn, &root, "solvator", &solvator_input(), SOLVATOR, "length mismatch in geometry: expected 27, got 75");
    // (3) the single-atom K⁺ Freq with the old zero-mode parse failure.
    let potassium = completed_with_old_error(
        &conn,
        &root,
        "K+",
        &potassium_input(),
        POTASSIUM,
        ".hess: malformed $vibrational_frequencies: 3 exact-zero (trans/rot) modes; expected 5 (linear) or 6",
    );
    // (4) a parse-failed job whose dir is gone from this machine.
    let missing_dir = completed_with_old_error(&conn, &root, "gone", &ethane_input(), ETHANE, "some old reason");
    std::fs::remove_dir_all(get_job_conn(&conn, &missing_dir).unwrap().job_dir.unwrap()).unwrap();
    // (5) a parsed v6 job whose files now fail the current parse: its property file swapped for
    //     the K⁺ one, so the 8-atom ethane input no longer matches (a geometry ParseFailed).
    let parsed_now_fails = stale_parsed_ethane(&conn, &root);
    let dir = PathBuf::from(get_job_conn(&conn, &parsed_now_fails).unwrap().job_dir.unwrap());
    std::fs::copy(fixtures().join("single_atom_k/input.property.txt"), dir.join("input.property.txt")).unwrap();
    // Not listed: a FAILED calculation holding an old row, and a completed job whose error is not
    // a results-parse failure.
    let failed_calc = stale_parsed_ethane(&conn, &root);
    finalize_job_conn(&conn, &failed_calc, JobStatus::Failed, Some("ORCA did not terminate normally")).unwrap();
    let other_error = completed_job(&conn, &root, "other", &ethane_input(), ETHANE);
    set_job_parse_error_conn(&conn, &other_error, "some other note").unwrap();
    World { conn, root, stale_ok, solvator, potassium, missing_dir, parsed_now_fails, failed_calc, other_error }
}

fn outcome_of<'a>(outcomes: &'a [ReparseOutcome], id: &str) -> &'a ReparseOutcome {
    outcomes.iter().find(|o| o.job_id == id).unwrap_or_else(|| panic!("no outcome for {id}"))
}

#[test]
fn the_dry_run_lists_exactly_the_stale_jobs_with_their_reasons() {
    let w = world("list");
    let scan = list_stale_jobs_conn(&w.conn).unwrap();
    assert_eq!(scan.parser_version, PARSER_VERSION);
    let ids: Vec<&str> = scan.jobs.iter().map(|j| j.job_id.as_str()).collect();
    for id in [&w.stale_ok, &w.solvator, &w.potassium, &w.missing_dir, &w.parsed_now_fails] {
        assert!(ids.contains(&id.as_str()), "{id} is listed: {ids:?}");
    }
    assert!(!ids.contains(&w.failed_calc.as_str()), "a failed calculation is never re-parsed");
    assert!(!ids.contains(&w.other_error.as_str()), "a non-parse error is not a stale parse");
    assert_eq!(scan.jobs.len(), 5);
    let job = |id: &str| scan.jobs.iter().find(|j| j.job_id == id).unwrap();
    assert_eq!((job(&w.stale_ok).reason, job(&w.stale_ok).stored_parser_version), (StaleReason::OldParserVersion, Some(6)));
    assert_eq!((job(&w.solvator).reason, job(&w.solvator).stored_parser_version), (StaleReason::ParseFailed, None));
    assert!(!job(&w.missing_dir).dir_present && job(&w.solvator).dir_present);
    std::fs::remove_dir_all(&w.root).ok();
}

/// The dry run WRITES NOTHING. Negative-control target: a list that also retires the errors it
/// lists (or re-parses) changes the snapshot and the change counter.
#[test]
fn the_dry_run_writes_nothing() {
    let w = world("dry");
    let before = snapshot(&w.conn);
    let changes = w.conn.total_changes();
    let scan = list_stale_jobs_conn(&w.conn).unwrap();
    assert_eq!(scan.jobs.len(), 5);
    assert_eq!(w.conn.total_changes(), changes, "the dry run made a database change");
    assert_eq!(snapshot(&w.conn), before, "the dry run changed a row");
    std::fs::remove_dir_all(&w.root).ok();
}

/// The bulk run, case by case (the brief's five), then run again: idempotent.
#[test]
fn the_bulk_reparse_applies_each_case_and_is_idempotent() {
    let w = world("bulk");
    let failing_row = results_row(&w.conn, &w.parsed_now_fails).unwrap();
    let missing_before = get_job_conn(&w.conn, &w.missing_dir).unwrap();

    let outcomes = reparse_stale_jobs_with(|| Ok(&w.conn), |_, _| {}).unwrap();
    assert_eq!(outcomes.len(), 5);

    // (1) the stale parsed job: re-parsed with the current parser.
    let o = outcome_of(&outcomes, &w.stale_ok);
    assert_eq!((o.result, o.old_status, o.new_status, o.error.as_deref()), (ReparseResult::Parsed, JobStatus::Parsed, JobStatus::Parsed, None));
    assert_eq!(results_row(&w.conn, &w.stale_ok).unwrap().1, PARSER_VERSION);

    // (2) SOLVATOR: routed past the single-structure parse → completed, the old error retired.
    let o = outcome_of(&outcomes, &w.solvator);
    assert_eq!((o.result, o.old_status, o.new_status), (ReparseResult::NoArtifact, JobStatus::Completed, JobStatus::Completed));
    let j = get_job_conn(&w.conn, &w.solvator).unwrap();
    assert_eq!((j.status, j.error_message), (JobStatus::Completed, None));
    assert!(results_row(&w.conn, &w.solvator).is_none(), "the cluster is stored nowhere");

    // (3) K⁺: now parses → parsed, error cleared, the energy written.
    let o = outcome_of(&outcomes, &w.potassium);
    assert_eq!((o.result, o.new_status), (ReparseResult::Parsed, JobStatus::Parsed));
    let j = get_job_conn(&w.conn, &w.potassium).unwrap();
    assert_eq!((j.status, j.error_message.as_deref()), (JobStatus::Parsed, None));
    assert!(j.energy.is_some());

    // (4) the missing dir: skipped and reported, the row untouched.
    let o = outcome_of(&outcomes, &w.missing_dir);
    assert_eq!(o.result, ReparseResult::Skipped);
    assert!(o.error.as_deref().unwrap().contains("not on this machine"), "{:?}", o.error);
    let j = get_job_conn(&w.conn, &w.missing_dir).unwrap();
    assert_eq!((j.status, &j.error_message), (missing_before.status, &missing_before.error_message));

    // (5) parsed, and the re-parse now fails: NOT downgraded — status, row and error kept, the
    //     failure reported.
    let o = outcome_of(&outcomes, &w.parsed_now_fails);
    assert_eq!((o.result, o.old_status, o.new_status), (ReparseResult::KeptPreviousParseFailed, JobStatus::Parsed, JobStatus::Parsed));
    assert!(o.error.as_deref().unwrap().starts_with("parse failed: "), "{:?}", o.error);
    assert!(o.error.as_deref().unwrap().ends_with("; previous results kept"), "{:?}", o.error);
    let j = get_job_conn(&w.conn, &w.parsed_now_fails).unwrap();
    assert_eq!((j.status, j.error_message.as_deref()), (JobStatus::Parsed, None), "no downgrade, no error stamped");
    assert_eq!(results_row(&w.conn, &w.parsed_now_fails).unwrap(), failing_row, "the previous row is byte-identical");

    // The jobs that were never listed are untouched.
    assert_eq!(get_job_conn(&w.conn, &w.failed_calc).unwrap().status, JobStatus::Failed);
    assert_eq!(get_job_conn(&w.conn, &w.other_error).unwrap().error_message.as_deref(), Some("some other note"));

    // Idempotent: a second run lists only what could not be resolved, and changes no row.
    let after_first = snapshot(&w.conn);
    let again = reparse_stale_jobs_with(|| Ok(&w.conn), |_, _| {}).unwrap();
    let mut ids: Vec<&str> = again.iter().map(|o| o.job_id.as_str()).collect();
    ids.sort();
    let mut expected = vec![w.missing_dir.as_str(), w.parsed_now_fails.as_str()];
    expected.sort();
    assert_eq!(ids, expected);
    assert_eq!(snapshot(&w.conn), after_first, "a second run changes nothing");
    std::fs::remove_dir_all(&w.root).ok();
}

/// Per-job transactional: when a write AFTER the results row fails (here the status update,
/// refused by a trigger), the whole job rolls back — the previous results row survives and the
/// outcome is `Error`; the run goes on to the next job.
#[test]
fn a_failure_after_the_row_is_written_rolls_the_job_back() {
    let (conn, root) = test_db("rollback");
    let id = stale_parsed_ethane(&conn, &root);
    let other = completed_with_old_error(&conn, &root, "K+", &potassium_input(), POTASSIUM, "old");
    let before = results_row(&conn, &id).unwrap();
    conn.execute_batch(&format!(
        "CREATE TRIGGER refuse BEFORE UPDATE OF status ON jobs WHEN OLD.id = '{id}' \
         BEGIN SELECT RAISE(ABORT, 'refused by test'); END;"
    ))
    .unwrap();
    let outcomes = reparse_stale_jobs_with(|| Ok(&conn), |_, _| {}).unwrap();
    let o = outcome_of(&outcomes, &id);
    assert_eq!(o.result, ReparseResult::Error);
    assert!(o.error.as_deref().unwrap().contains("refused by test"));
    assert_eq!(results_row(&conn, &id).unwrap(), before, "the previous row survived the rollback");
    assert_eq!(outcome_of(&outcomes, &other).result, ReparseResult::Parsed, "the run went on");
    std::fs::remove_dir_all(&root).ok();
}

/// The re-parse applies the SAME status transition as the poller's post-completion parse on a
/// fresh `completed` job, for each outcome class: Parsed (K⁺), NoArtifact (SOLVATOR) and
/// ParseFailed (an ethane input over the K⁺ property). The only difference is the one a re-parse
/// exists for: the old results-parse error is cleared on Parsed / NoArtifact.
#[test]
fn the_reparse_transition_matches_the_post_completion_parse() {
    let (conn, root) = test_db("parity");
    let mismatched: &[(&str, &str)] = &[("single_atom_k/input.property.txt", "input.property.txt")];
    for (title, input, files) in [
        ("K+", potassium_input(), POTASSIUM),
        ("solvator", solvator_input(), SOLVATOR),
        ("mismatch", ethane_input(), mismatched),
    ] {
        let fresh = completed_job(&conn, &root, title, &input, files);
        let poller_status = parse_results_after_completion(&conn, &fresh);
        let poller_error = get_job_conn(&conn, &fresh).unwrap().error_message;

        let stale = completed_with_old_error(&conn, &root, title, &input, files, "old reason");
        let o = reparse_one_conn(&conn, &stale).unwrap();
        let j = get_job_conn(&conn, &stale).unwrap();
        assert_eq!(j.status, poller_status, "{title}: status");
        assert_eq!(o.new_status, poller_status, "{title}: reported status");
        assert_eq!(j.error_message, poller_error, "{title}: error");
    }
    std::fs::remove_dir_all(&root).ok();
}

/// The per-job button's core (`reparse_job_conn`) on the SOLVATOR job ends `completed` WITHOUT the
/// old error (before Part B, `NoArtifact` left the stale "27 vs 75" error in place).
#[test]
fn the_per_job_reparse_clears_a_solvator_jobs_old_error() {
    let (conn, root) = test_db("perjob");
    let id = completed_with_old_error(&conn, &root, "solvator", &solvator_input(), SOLVATOR, "length mismatch in geometry: expected 27, got 75");
    let job = crate::commands::jobs::reparse_job_conn(&conn, &id).unwrap();
    assert_eq!((job.status, job.error_message), (JobStatus::Completed, None));
    std::fs::remove_dir_all(&root).ok();
}

/// A status that is not re-parsed is skipped without a write, even when asked for directly.
#[test]
fn a_failed_calculation_is_skipped_by_the_per_job_core() {
    let (conn, root) = test_db("skip");
    let id = stale_parsed_ethane(&conn, &root);
    finalize_job_conn(&conn, &id, JobStatus::Failed, Some("boom")).unwrap();
    let before = snapshot(&conn);
    let o = reparse_one_conn(&conn, &id).unwrap();
    assert_eq!((o.result, o.new_status), (ReparseResult::Skipped, JobStatus::Failed));
    assert_eq!(snapshot(&conn), before);
    std::fs::remove_dir_all(&root).ok();
}

/// The wire names the frontend mirror (`src/types.ts` `StaleJob` / `ReparseOutcome`) matches.
#[test]
fn the_wire_names_match_the_frontend_mirror() {
    let o = ReparseOutcome {
        job_id: "j".into(),
        title: "t".into(),
        old_status: JobStatus::Parsed,
        new_status: JobStatus::Parsed,
        result: ReparseResult::KeptPreviousParseFailed,
        error: Some("e".into()),
    };
    assert_eq!(
        serde_json::to_value(&o).unwrap(),
        serde_json::json!({"job_id": "j", "title": "t", "old_status": "parsed", "new_status": "parsed", "result": "kept_previous_parse_failed", "error": "e"})
    );
    let names: Vec<serde_json::Value> = [
        ReparseResult::Parsed,
        ReparseResult::NoArtifact,
        ReparseResult::Failed,
        ReparseResult::KeptPreviousParseFailed,
        ReparseResult::KeptPreviousNoResult,
        ReparseResult::Skipped,
        ReparseResult::Error,
    ]
    .iter()
    .map(|r| serde_json::to_value(r).unwrap())
    .collect();
    assert_eq!(names, ["parsed", "no_artifact", "failed", "kept_previous_parse_failed", "kept_previous_no_result", "skipped", "error"]);
    assert_eq!(serde_json::to_value(StaleReason::OldParserVersion).unwrap(), "old_parser_version");
    assert_eq!(serde_json::to_value(StaleReason::ParseFailed).unwrap(), "parse_failed");
}

// --- Fix round (verifier, 2026-12-05) ------------------------------------------------------------

/// MEDIUM-1 — the `NoArtifact` half of the no-downgrade guard. A stale `parsed` job whose re-parse
/// now stores NO results — (a) its input is a GOAT search, which the current parser routes away;
/// (b) its `input.property.txt` is gone — is `KeptPreviousNoResult`: status still `parsed`, the
/// results row byte-identical, the message untouched, and the reason names which case it is (not
/// "parse failed"). Negative-control target: disabling that guard alone (`NoArtifact if old ==
/// Parsed`) sends both to the completed `NoArtifact` arm → red.
#[test]
fn a_parsed_job_that_now_stores_no_results_keeps_its_previous_results() {
    let (conn, root) = test_db("kept-noresult");
    // (a) GOAT: a parsed ethane row, its input now carrying a GOAT keyword line.
    let goat = stale_parsed_ethane(&conn, &root);
    conn.execute("UPDATE jobs SET input_content = '! XTB GOAT' || char(10) || input_content WHERE id = ?1", [&goat]).unwrap();
    // (b) the property file removed from the job directory.
    let gone = stale_parsed_ethane(&conn, &root);
    std::fs::remove_file(PathBuf::from(get_job_conn(&conn, &gone).unwrap().job_dir.unwrap()).join("input.property.txt")).unwrap();
    let rows: Vec<_> = [&goat, &gone].iter().map(|id| results_row(&conn, id).unwrap()).collect();

    let outcomes = reparse_stale_jobs_with(|| Ok(&conn), |_, _| {}).unwrap();
    for (id, row, why) in [
        (&goat, &rows[0], "the current parser stores no results for this job type (routed away); previous results kept"),
        (&gone, &rows[1], "no `input.property.txt` in the job directory; previous results kept"),
    ] {
        let o = outcome_of(&outcomes, id);
        assert_eq!((o.result, o.old_status, o.new_status), (ReparseResult::KeptPreviousNoResult, JobStatus::Parsed, JobStatus::Parsed));
        assert_eq!(o.error.as_deref(), Some(why));
        let j = get_job_conn(&conn, id).unwrap();
        assert_eq!((j.status, j.error_message), (JobStatus::Parsed, None), "status kept, nothing stamped");
        assert_eq!(&results_row(&conn, id).unwrap(), row, "the previous row is byte-identical");
    }
    std::fs::remove_dir_all(&root).ok();
}

/// MEDIUM-2 (a) — a stale `parsed` remote job carrying the poller's ended-first note: a successful
/// re-parse keeps the note byte for byte (it is not a parse failure). Negative-control target: an
/// unconditional clear on `Parsed` → red.
#[test]
fn a_successful_reparse_keeps_a_note_that_is_not_a_parse_failure() {
    let (conn, root) = test_db("note-parsed");
    let id = stale_parsed_ethane(&conn, &root);
    set_job_parse_error_conn(&conn, &id, crate::poller::ENDED_FIRST_NOTE).unwrap();
    let o = reparse_one_conn(&conn, &id).unwrap();
    assert_eq!(o.result, ReparseResult::Parsed);
    assert_eq!(get_job_conn(&conn, &id).unwrap().error_message.as_deref(), Some(crate::poller::ENDED_FIRST_NOTE));
    std::fs::remove_dir_all(&root).ok();
}

/// MEDIUM-2 (b) — a `completed` job whose message is `results parse failed: old` + the note on the
/// next line (the poller's order). A re-parse that fails again replaces ONLY the prefixed line; one
/// that succeeds retires it and leaves the note alone.
#[test]
fn a_reparse_replaces_or_retires_only_the_parse_failure_line() {
    let (conn, root) = test_db("note-completed");
    let note = crate::poller::ENDED_FIRST_NOTE;
    let mismatched: &[(&str, &str)] = &[("single_atom_k/input.property.txt", "input.property.txt")];
    let id = completed_job(&conn, &root, "remote ethane", &ethane_input(), mismatched);
    set_job_parse_error_conn(&conn, &id, &format!("results parse failed: old\n{note}")).unwrap();

    let o = reparse_one_conn(&conn, &id).unwrap();
    assert_eq!(o.result, ReparseResult::Failed);
    let msg = get_job_conn(&conn, &id).unwrap().error_message.unwrap();
    let new_line = results_parse_failed_message(o.error.as_deref().unwrap());
    assert_eq!(msg, format!("{new_line}\n{note}"), "the new failure line replaced the old one; the note kept");
    assert_ne!(new_line, "results parse failed: old");

    // Fix the files: the re-parse now succeeds → the failure line retired, the note alone kept.
    let dir = PathBuf::from(get_job_conn(&conn, &id).unwrap().job_dir.unwrap());
    std::fs::copy(fixtures().join("property_optfreq_ethane.property.txt"), dir.join("input.property.txt")).unwrap();
    let o = reparse_one_conn(&conn, &id).unwrap();
    assert_eq!(o.result, ReparseResult::Parsed);
    assert_eq!(get_job_conn(&conn, &id).unwrap().error_message.as_deref(), Some(note));
    std::fs::remove_dir_all(&root).ok();
}

/// A `completed` job whose parse-failure line is not the first line is still listed as stale.
#[test]
fn a_parse_failure_line_after_another_line_is_still_stale() {
    let (conn, root) = test_db("note-first");
    let id = completed_job(&conn, &root, "x", &ethane_input(), ETHANE);
    set_job_parse_error_conn(&conn, &id, "some note\nresults parse failed: old").unwrap();
    let other = completed_job(&conn, &root, "y", &ethane_input(), ETHANE);
    set_job_parse_error_conn(&conn, &other, "a note mentioning results parse failed: inline").unwrap();
    let ids: Vec<String> = list_stale_jobs_conn(&conn).unwrap().jobs.into_iter().map(|j| j.job_id).collect();
    assert_eq!(ids, [id], "only a LINE that starts with the prefix counts");
    std::fs::remove_dir_all(&root).ok();
}

/// The pure line rule.
#[test]
fn error_message_with_parse_failure_touches_only_the_prefixed_lines() {
    let f = |e: Option<&str>, n: Option<&str>| error_message_with_parse_failure(e, n);
    assert_eq!(f(None, None), None);
    assert_eq!(f(Some("results parse failed: a"), None), None);
    assert_eq!(f(Some("results parse failed: a\nnote"), None).as_deref(), Some("note"));
    assert_eq!(f(Some("note  \n results parse failed: not at line start"), None).as_deref(), Some("note  \n results parse failed: not at line start"));
    assert_eq!(f(Some("results parse failed: a\nnote"), Some("results parse failed: b")).as_deref(), Some("results parse failed: b\nnote"));
    assert_eq!(f(Some("note"), Some("results parse failed: b")).as_deref(), Some("results parse failed: b\nnote"));
    assert_eq!(f(None, Some("results parse failed: b")).as_deref(), Some("results parse failed: b"));
    assert_eq!(f(Some("x\nresults parse failed: a\ny"), Some("results parse failed: b")).as_deref(), Some("x\nresults parse failed: b\ny"));
    // A failure message with a line break is recorded as ONE line.
    assert_eq!(results_parse_failed_message("a\nb"), "results parse failed: a b");
}

/// LOW-3 — the lock fails on the second job: that job is `Error`, the rest `Skipped` ("the run
/// stopped"), and the first job's committed outcome is returned, not lost to an `Err`.
#[test]
fn a_lock_failure_mid_run_stops_and_keeps_the_outcomes_so_far() {
    let (conn, root) = test_db("lockfail");
    let ids: Vec<String> = (0..3).map(|_| stale_parsed_ethane(&conn, &root)).collect();
    let mut calls = 0;
    let outcomes = reparse_stale_jobs_with(
        || {
            calls += 1;
            // Call 1 lists, call 2 runs job 1, call 3 (job 2) fails.
            if calls == 3 { Err(AppError::Internal("database mutex poisoned".into())) } else { Ok(&conn) }
        },
        |_, _| {},
    )
    .expect("the outcomes so far are returned");
    let results: Vec<ReparseResult> = outcomes.iter().map(|o| o.result).collect();
    assert_eq!(results, [ReparseResult::Parsed, ReparseResult::Error, ReparseResult::Skipped]);
    assert!(outcomes[1].error.as_deref().unwrap().contains("database mutex poisoned"));
    assert!(outcomes[2].error.as_deref().unwrap().starts_with("not attempted: the run stopped"));
    assert_eq!(results_row(&conn, &outcomes[0].job_id).unwrap().1, PARSER_VERSION, "job 1 stays committed");
    assert_eq!(results_row(&conn, &outcomes[2].job_id).unwrap().1, 6, "job 3 untouched");
    assert_eq!(ids.len(), 3);
    std::fs::remove_dir_all(&root).ok();
}

/// LOW-4 — progress is reported after every job, k of N, in run order.
#[test]
fn progress_is_reported_k_of_n() {
    let w = world("progress");
    let mut seen = Vec::new();
    let outcomes = reparse_stale_jobs_with(|| Ok(&w.conn), |p, o| seen.push((p.done, p.total, p.job_id.clone(), o.job_id.clone()))).unwrap();
    assert_eq!(seen.len(), 5);
    for (k, (done, total, pid, oid)) in seen.iter().enumerate() {
        assert_eq!((*done, *total), (k + 1, 5));
        assert_eq!((pid, oid), (&outcomes[k].job_id, &outcomes[k].job_id));
    }
    std::fs::remove_dir_all(&w.root).ok();
}

// --- Live gate (2026-12-05): the bulk run froze the window ---------------------------------------

/// The bulk run's per-job emit is the progress event ONLY — no `job:status` (each one made two
/// screens re-read over IPC; ~640 of them froze the window). Driven through the real run over the
/// five-case world, recording what `emit_after_job` emits. Negative-control target: re-adding a
/// per-job `job:status` in `emit_after_job` → red.
#[test]
fn the_bulk_run_emits_only_progress_per_job() {
    let w = world("emits");
    let mut emitted: Vec<(String, serde_json::Value)> = Vec::new();
    let mut record = |name: &str, payload: serde_json::Value| emitted.push((name.to_string(), payload));
    let outcomes = reparse_stale_jobs_with(|| Ok(&w.conn), |step, o| emit_after_job(&mut record, step, o)).unwrap();
    assert_eq!(outcomes.len(), 5);
    let names: Vec<&str> = emitted.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec![REPARSE_PROGRESS_EVENT; 5], "one progress event per job and nothing else");
    assert_eq!(emitted[4].1["done"], 5);
    assert_eq!(emitted[4].1["total"], 5);
    std::fs::remove_dir_all(&w.root).ok();
}

/// The command itself emits through `emit_after_job` only — it never calls the `job:status`
/// emitter directly (a source pin over the command's body).
#[test]
fn the_bulk_command_has_no_direct_job_status_emit() {
    let src = include_str!("reparse.rs");
    let start = src.find(concat!("pub async fn ", "reparse_stale_jobs(")).expect("the command");
    let body = &src[start..start + src[start..].find("\n}\n").expect("the fn ends")];
    assert!(body.contains("emit_after_job("), "the command emits through the pinned decision");
    for banned in [concat!("emit_", "status"), concat!("job", ":status")] {
        assert!(!body.contains(banned), "the bulk command must not emit `{banned}`");
    }
}

/// One bulk run at a time: a second claim while the first is held is a named `Conflict`; the
/// flag is released when the guard drops, so the next run may start.
#[test]
fn a_second_bulk_run_is_refused_while_one_runs() {
    static FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let first = BulkRunGuard::acquire(&FLAG).expect("the first run starts");
    match BulkRunGuard::acquire(&FLAG) {
        Err(AppError::Conflict(m)) => assert_eq!(m, "a bulk re-parse is already running"),
        Err(e) => panic!("expected Conflict, got {e}"),
        Ok(_) => panic!("a second run must be refused while the first runs"),
    }
    drop(first);
    assert!(BulkRunGuard::acquire(&FLAG).is_ok(), "released when the first run ends");
}
