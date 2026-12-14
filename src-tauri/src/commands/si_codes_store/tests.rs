//! Tests for the SI-code database side (`commands::si_codes_store`): the assignment transaction and
//! the seed import, on real migrated databases. Each invariant's named assertion goes red under the
//! control listed on its test.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rusqlite::Connection;

use super::*;
use crate::commands::si_codes::SiUnitJob;
use crate::db::init_db;

// Canonical lower-case UUIDs, as job ids are.
const J1: &str = "00000000-0000-4000-8000-000000000001";
const J2: &str = "00000000-0000-4000-8000-000000000002";
const J3: &str = "00000000-0000-4000-8000-000000000003";
const J4: &str = "00000000-0000-4000-8000-000000000004";
const GONE: &str = "00000000-0000-4000-8000-0000000000ff";

/// A migrated database in its own temp dir.
fn test_db() -> (Connection, PathBuf) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("orcastudio-si-codes-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    std::fs::remove_dir_all(&dir).ok();
    (init_db(&dir).unwrap(), dir)
}

fn add_group(conn: &Connection, id: &str, parent: Option<&str>) {
    conn.execute("INSERT INTO groups (id, name, parent_id) VALUES (?1, ?1, ?2)", rusqlite::params![id, parent]).unwrap();
}

fn add_job(conn: &Connection, id: &str, status: &str, group: Option<&str>) {
    conn.execute(
        "INSERT INTO jobs (id, title, input_content, status, group_id) VALUES (?1, 't', '! SP', ?2, ?3)",
        rusqlite::params![id, status, group],
    )
    .unwrap();
}

/// Every stored row as `(job_id, code, source)`, by code.
fn rows(conn: &Connection) -> Vec<(String, String, String)> {
    let mut stmt = conn.prepare("SELECT job_id, prefix, number, source FROM si_codes ORDER BY prefix, number").unwrap();
    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, format!("{}-{:03}", r.get::<_, String>(1)?, r.get::<_, i64>(2)?), r.get::<_, String>(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn unit(unit_id: &str, jobs: &[(&str, &str)]) -> SiUnit {
    SiUnit {
        unit_id: unit_id.to_string(),
        name: unit_id.to_string(),
        jobs: jobs.iter().map(|(id, status)| SiUnitJob { job_id: id.to_string(), status: status.to_string() }).collect(),
    }
}

fn prefixes(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(u, p)| (u.to_string(), p.to_string())).collect()
}

fn seed_row(conn: &Connection, job: &str, code: &str) {
    let code = SiCode::parse_canonical(code).unwrap();
    insert_code(conn, job, &code, CodeSource::Seed).unwrap();
}

fn invalid_message(result: Result<SeedReport, AppError>) -> String {
    match result {
        Err(AppError::Invalid(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

// --- the assignment -----------------------------------------------------------------------------

/// Item 2, Assignment: numbering continues from the prefix's maximum over every row — a reserved row
/// of a deleted job included — in folder order, drafts skipped, `source = 'export'`; a second run
/// assigns nothing new. NEGATIVE CONTROL: read the maximum over existing jobs only (`WHERE EXISTS` in
/// `read_stored_codes`) → `E1-005` is issued again → red at `[ctl:assign_numbering]`.
#[test]
fn assignment_continues_past_reserved_rows_in_folder_order_and_only_once() {
    let (conn, dir) = test_db();
    for (id, status) in [(J1, "parsed"), (J2, "draft"), (J3, "failed"), (J4, "running")] {
        add_job(&conn, id, status, None);
    }
    seed_row(&conn, GONE, "E1-005");
    seed_row(&conn, J1, "E1-001");
    let units = [unit("g", &[(J4, "running"), (J1, "parsed"), (J2, "draft"), (J3, "failed")])];

    let got = assign_si_codes_conn(&conn, &units, &prefixes(&[("g", "E1")]), &[]).unwrap();
    let got: Vec<(&str, &str)> = got.iter().map(|c| (c.job_id.as_str(), c.code.as_str())).collect();
    assert_eq!(got, [(J4, "E1-006"), (J3, "E1-007")], "[ctl:assign_numbering]");
    assert_eq!(
        rows(&conn),
        [
            (J1.into(), "E1-001".into(), "seed".into()),
            (GONE.into(), "E1-005".into(), "seed".into()),
            (J4.into(), "E1-006".into(), "export".into()),
            (J3.into(), "E1-007".into(), "export".into()),
        ]
    );

    let before = rows(&conn);
    let again = assign_si_codes_conn(&conn, &units, &prefixes(&[]), &[]).unwrap();
    assert_eq!(again, vec![], "a second run has nothing to code, needs no prefix");
    assert_eq!(rows(&conn), before);
    std::fs::remove_dir_all(&dir).ok();
}

/// One transaction: a failure half-way leaves no row. A test-only trigger fails the second insert
/// after the first succeeded, and the whole assignment rolls back. (A2: overlapping units, the way
/// this test first provoked the failure, are now refused before any write — `check_disjoint`.)
/// NEGATIVE CONTROL: commit after each insert (`tx.execute_batch("COMMIT; BEGIN IMMEDIATE")`) → the
/// first code stays → red at `[ctl:assign_one_tx]`.
#[test]
fn a_failure_half_way_through_the_assignment_writes_nothing() {
    let (conn, dir) = test_db();
    add_job(&conn, J1, "parsed", None);
    add_job(&conn, J2, "parsed", None);
    conn.execute_batch(&format!(
        "CREATE TRIGGER planted_failure BEFORE INSERT ON si_codes WHEN NEW.job_id = '{J2}' BEGIN SELECT RAISE(ABORT, 'planted failure'); END;"
    ))
    .unwrap();
    let units = [unit("a", &[(J1, "parsed"), (J2, "parsed")])];
    let err = assign_si_codes_conn(&conn, &units, &prefixes(&[("a", "E1")]), &["E1".into()]).unwrap_err();
    assert!(err.to_string().contains("planted failure"), "the planted trigger stopped the second insert: {err}");
    assert_eq!(rows(&conn), vec![], "[ctl:assign_one_tx] nothing written");
    std::fs::remove_dir_all(&dir).ok();
}

/// Every refusal comes before any write: an unconfirmed new prefix, the per-unit rule (N-MED-1 on
/// stored rows), and — re-checked inside the transaction — a job that vanished since the caller read
/// it (refused, the earlier jobs' codes rolled back with it). NEGATIVE CONTROL: remove the
/// vanished-job check → the missing job gets a code → red at `[ctl:assign_vanished]`.
#[test]
fn a_refused_assignment_writes_nothing() {
    let (conn, dir) = test_db();
    for id in [J1, J2, J3] {
        add_job(&conn, id, "parsed", None);
    }
    let one = [unit("g", &[(J1, "parsed")])];
    let err = assign_si_codes_conn(&conn, &one, &prefixes(&[("g", "E1")]), &[]).unwrap_err();
    assert!(err.to_string().contains("no codes yet") && err.to_string().contains("E1-001"), "{err}");
    assert_eq!(rows(&conn), vec![], "new_prefixes missing: nothing written");

    seed_row(&conn, J1, "E3-001");
    let siblings = [unit("s1", &[(J1, "parsed")]), unit("s2", &[(J2, "parsed")])];
    let err = assign_si_codes_conn(&conn, &siblings, &prefixes(&[("s2", "E3")]), &[]).unwrap_err();
    assert!(err.to_string().contains("cannot take prefix E3"), "{err}");
    assert_eq!(rows(&conn).len(), 1, "the per-unit refusal: nothing written");

    let vanished = [unit("g", &[(J2, "parsed"), (J3, "parsed"), (GONE, "parsed")])];
    let result = assign_si_codes_conn(&conn, &vanished, &prefixes(&[("g", "E9")]), &["E9".into()]);
    assert!(matches!(&result, Err(AppError::Conflict(m)) if m.contains(GONE)), "[ctl:assign_vanished] {result:?}");
    assert_eq!(rows(&conn).len(), 1, "the vanished job: nothing written");
    std::fs::remove_dir_all(&dir).ok();
}

// --- the seed -----------------------------------------------------------------------------------

/// A bundle-shaped file: BOM, CRLF, extra columns, a quoted title holding a comma and a quote.
fn bundle_csv(lines: &[(&str, &str)]) -> String {
    let mut text = String::from("\u{feff}code,job_id,title,group,status\r\n");
    for (code, job) in lines {
        text.push_str(&format!("{code},{job},\"E1 GOAT, \"\"uni\"\"\",\"E1, minima\",parsed\r\n"));
    }
    text
}

/// The happy path, a reserved row, and idempotence: every new row is inserted with `source = 'seed'`;
/// a job not in the database is inserted as a reserved row and reported; a second run of the same
/// file is all `unchanged`. NEGATIVE CONTROL: skip a job missing from `jobs` instead of reserving
/// its code → red at `[ctl:seed_reserved]`.
#[test]
fn a_seed_inserts_reserves_missing_jobs_and_reruns_as_unchanged() {
    let (conn, dir) = test_db();
    add_job(&conn, J1, "parsed", None);
    add_job(&conn, J2, "failed", None);
    let text = bundle_csv(&[("E1-001", J1), ("E1-002", GONE), ("E2-001", J2)]);

    let report = seed_conn(&conn, &text, false).unwrap();
    assert_eq!(
        report,
        SeedReport { inserted: 3, unchanged: 0, reserved_missing_jobs: vec![GONE.into()], prefixes_spanning_roots: vec![] },
        "[ctl:seed_reserved]"
    );
    assert_eq!(
        rows(&conn),
        [(J1.into(), "E1-001".into(), "seed".into()), (GONE.into(), "E1-002".into(), "seed".into()), (J2.into(), "E2-001".into(), "seed".into())]
    );

    let again = seed_conn(&conn, &text, false).unwrap();
    assert_eq!(again, SeedReport { inserted: 0, unchanged: 3, reserved_missing_jobs: vec![], prefixes_spanning_roots: vec![] });
    assert_eq!(rows(&conn).len(), 3);
    std::fs::remove_dir_all(&dir).ok();
}

/// `dry_run` checks and reports exactly what the real run would, and writes nothing. NEGATIVE
/// CONTROL: ignore `dry_run` (insert and commit always) → red at `[ctl:seed_dry_run]`.
#[test]
fn a_dry_run_reports_and_writes_nothing() {
    let (conn, dir) = test_db();
    add_job(&conn, J1, "parsed", None);
    let text = bundle_csv(&[("E1-001", J1), ("E1-002", GONE)]);
    let dry = seed_conn(&conn, &text, true).unwrap();
    assert_eq!(rows(&conn), vec![], "[ctl:seed_dry_run] nothing written");
    let real = seed_conn(&conn, &text, false).unwrap();
    assert_eq!(dry, real, "the dry run reports what the real run does");
    assert_eq!(rows(&conn).len(), 2);
    std::fs::remove_dir_all(&dir).ok();
}

/// Item 2's canonical-code rule: `E1-01`, `E1-0001`, `E1-000` and `e1-001` are refused — never read
/// as `E1-001` — each named by line, and nothing is written (all or nothing: the valid line 2 is not
/// inserted either). NEGATIVE CONTROL: drop a bad line instead of refusing the file (no `BadCode`
/// pushed in `parse_seed`) → the valid line is inserted → red at `[ctl:seed_atomic]`.
#[test]
fn non_canonical_codes_are_refused_and_nothing_is_written() {
    let (conn, dir) = test_db();
    for id in [J1, J2, J3, J4] {
        add_job(&conn, id, "parsed", None);
    }
    let text = bundle_csv(&[("E1-001", GONE), ("E1-01", J1), ("E1-0001", J2), ("E1-000", J3), ("e1-001", J4)]);
    let result = seed_conn(&conn, &text, false);
    assert_eq!(rows(&conn), vec![], "[ctl:seed_atomic] nothing written");
    let message = invalid_message(result);
    for (line, code) in [(3, "E1-01"), (4, "E1-0001"), (5, "E1-000"), (6, "e1-001")] {
        assert!(message.contains(&format!("line {line}: code \"{code}\" is not a canonical code")), "{message}");
    }
    assert!(message.contains("(4 problem(s))"), "{message}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Every other refusal of item 2's seeding, each named, nothing written: a bad job id (upper case,
/// braces, short), a job or a code twice in the file, a job that already has another code, a code
/// already held by another job — a reserved row's included — and a draft job.
#[test]
fn every_seed_refusal_is_named_and_writes_nothing() {
    let (conn, dir) = test_db();
    add_job(&conn, J1, "parsed", None);
    add_job(&conn, J2, "parsed", None);
    add_job(&conn, J3, "draft", None);
    seed_row(&conn, J1, "E1-001");
    seed_row(&conn, GONE, "E1-009");
    let before = rows(&conn);
    let refuse = |lines: &[(&str, &str)], expected: &str| {
        let message = invalid_message(seed_conn(&conn, &bundle_csv(lines), false));
        assert!(message.contains(expected), "expected {expected:?} in: {message}");
        assert_eq!(rows(&conn), before, "{expected}: nothing written");
    };
    refuse(&[("E5-001", "ABCDEF00-0000-4000-8000-000000000004")], "line 2: job_id \"ABCDEF00-0000-4000-8000-000000000004\" is not a lower-case hyphenated UUID");
    refuse(&[("E5-001", "{00000000-0000-4000-8000-000000000004}")], "is not a lower-case hyphenated UUID");
    refuse(&[("E5-001", "1234")], "line 2: job_id \"1234\" is not a lower-case hyphenated UUID");
    refuse(&[("E5-001", J4), ("E5-002", J4)], "line 3: job 00000000-0000-4000-8000-000000000004 is listed again (first on line 2)");
    refuse(&[("E5-001", J4), ("E5-001", J2)], "line 3: code E5-001 is listed again (first on line 2)");
    refuse(&[("E1-002", J1)], "line 2: job 00000000-0000-4000-8000-000000000001 already has code E1-001, not E1-002");
    refuse(&[("E1-001", J2)], "line 2: code E1-001 is already held by job 00000000-0000-4000-8000-000000000001");
    refuse(&[("E1-009", J2)], "line 2: code E1-009 is already held by job 00000000-0000-4000-8000-0000000000ff");
    refuse(&[("E5-001", J3)], "line 2: job 00000000-0000-4000-8000-000000000003 is a draft");
    std::fs::remove_dir_all(&dir).ok();
}

/// The file's own shape: a missing or doubled `code`/`job_id` header column, a line with the wrong
/// field count, broken quoting, no header at all. Header names and fields are trimmed of ASCII
/// whitespace; other columns are ignored.
#[test]
fn the_file_shape_is_checked_and_fields_are_trimmed() {
    let (conn, dir) = test_db();
    add_job(&conn, J1, "parsed", None);
    let refuse = |text: &str, expected: &str| {
        let message = invalid_message(seed_conn(&conn, text, false));
        assert!(message.contains(expected), "expected {expected:?} in: {message}");
    };
    refuse("", "the file has no header row");
    refuse("\u{feff}", "the file has no header row");
    refuse("id,job_id\r\nE1-001,x\r\n", "the header row needs exactly one \"code\" column");
    refuse("code,job,code\r\n", "the header row needs exactly one \"code\" column; the header row needs exactly one \"job_id\" column");
    refuse(&format!("code,job_id,title\r\nE1-001,{J1}\r\n"), "line 2: 2 fields, the header has 3");
    refuse(&format!("code,job_id\r\nE1-001,\"{J1}\r\n"), "line 2: a quoted field is never closed");
    refuse(&format!("code,job_id\r\nE1-001,{J1}\r\n\r\n"), "line 3: 1 fields, the header has 2");
    assert_eq!(rows(&conn), vec![]);

    let report = seed_conn(&conn, &format!("title, code ,job_id\n\"a, b\",  E1-001 ,\t{J1} \n"), false).unwrap();
    assert_eq!(report.inserted, 1);
    assert_eq!(rows(&conn), [(J1.into(), "E1-001".into(), "seed".into())]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A refusal names the first ten problems and counts the rest.
#[test]
fn a_refusal_names_the_first_ten_problems() {
    let (conn, dir) = test_db();
    let lines: Vec<(String, &str)> = (1..=12).map(|n| (format!("E1-{n:02}"), J1)).collect();
    let lines: Vec<(&str, &str)> = lines.iter().map(|(c, j)| (c.as_str(), *j)).collect();
    let message = invalid_message(seed_conn(&conn, &bundle_csv(&lines), false));
    assert!(message.contains("(12 problem(s))") && message.ends_with("; and 2 more"), "{message}");
    assert!(message.contains("line 11:") && !message.contains("line 12:") && !message.contains("line 13:"), "{message}");
    std::fs::remove_dir_all(&dir).ok();
}

/// `prefixes_spanning_roots` names a file prefix whose existing jobs sit under two project roots
/// (nested groups resolved to their top-level group), and not one under a single root.
#[test]
fn a_prefix_spanning_two_project_roots_is_reported() {
    let (conn, dir) = test_db();
    add_group(&conn, "root-a", None);
    add_group(&conn, "a-stage", Some("root-a"));
    add_group(&conn, "a-sub", Some("a-stage"));
    add_group(&conn, "root-b", None);
    add_job(&conn, J1, "parsed", Some("a-sub"));
    add_job(&conn, J2, "parsed", Some("root-a"));
    add_job(&conn, J3, "parsed", Some("root-b"));
    add_job(&conn, J4, "parsed", None);
    let text = bundle_csv(&[("E1-001", J1), ("E1-002", J2), ("E2-001", J3), ("E2-002", J4)]);
    assert_eq!(seed_conn(&conn, &text, true).unwrap().prefixes_spanning_roots, Vec::<String>::new());
    seed_row(&conn, J2, "E9-001");
    let text = bundle_csv(&[("E1-001", J1), ("E9-002", J3)]);
    assert_eq!(seed_conn(&conn, &text, false).unwrap().prefixes_spanning_roots, ["E9"], "E9: root-a (stored) and root-b (the file)");
    std::fs::remove_dir_all(&dir).ok();
}

/// Item 2: a file over 16 MB is refused before it is parsed, and so is one that is not UTF-8.
#[test]
fn an_oversized_or_non_utf8_file_is_refused() {
    let (_conn, dir) = test_db();
    let big = dir.join("big.csv");
    let file = std::fs::File::create(&big).unwrap();
    file.set_len(SEED_MAX_BYTES + 1).unwrap();
    let err = read_seed_file(&big).unwrap_err();
    assert!(matches!(&err, AppError::Invalid(m) if m.contains("larger than 16 MB")), "{err}");
    let exact = dir.join("exact.csv");
    std::fs::File::create(&exact).unwrap().set_len(SEED_MAX_BYTES).unwrap();
    assert!(read_seed_file(&exact).is_ok(), "exactly 16 MB is allowed");
    let latin1 = dir.join("latin1.csv");
    std::fs::write(&latin1, b"code,job_id\r\nE1-001,caf\xe9\r\n").unwrap();
    assert!(matches!(read_seed_file(&latin1), Err(AppError::Invalid(m)) if m.contains("not UTF-8")));
    std::fs::remove_dir_all(&dir).ok();
}

/// The seed against the research bundle's own `INDEX.csv` (read-only), on a fresh empty database: the
/// file parses, every code is canonical, every job id a UUID, and — no job being present — every row
/// would be a reserved one. Dry run only. Run by hand:
/// `ORCASTUDIO_SI_SEED_CSV=~/Documents/research/sultones/report/sultones_calculations/INDEX.csv cargo test seed_dry_run_on_the_bundle -- --ignored --nocapture`.
#[test]
#[ignore = "needs ORCASTUDIO_SI_SEED_CSV = a study's INDEX.csv"]
fn seed_dry_run_on_the_bundle_index() {
    let Ok(path) = std::env::var("ORCASTUDIO_SI_SEED_CSV") else {
        panic!("set ORCASTUDIO_SI_SEED_CSV to an INDEX.csv");
    };
    let (conn, dir) = test_db();
    let text = read_seed_file(std::path::Path::new(&path)).unwrap();
    let report = seed_conn(&conn, &text, true).unwrap();
    assert_eq!(report.inserted, report.reserved_missing_jobs.len());
    assert_eq!(rows(&conn), vec![]);
    let mut by_prefix: BTreeMap<String, usize> = BTreeMap::new();
    for record in parse_seed(&text).unwrap() {
        *by_prefix.entry(record.code.prefix().to_string()).or_insert(0) += 1;
    }
    eprintln!("{path}: {} rows would be inserted (all reserved on an empty DB); by prefix {by_prefix:?}", report.inserted);
    std::fs::remove_dir_all(&dir).ok();
}
