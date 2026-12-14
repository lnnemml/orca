//! The insert-only pin of `si_codes` (ADR-021 B12 amendment, item 2), belt and braces to the v30
//! triggers. Every literal SQL text in the non-test sources of `src-tauri/src` that names `si_codes`
//! — or one of its triggers, whose names contain it — must be one of three things:
//! - a plain insert: it starts `INSERT INTO si_codes`;
//! - a select: it starts `SELECT`;
//! - the v30 schema, exactly ([`V30_DDL`], a copy of `db::SI_CODES_V30_DDL`: changing the schema
//!   means changing this pin too), and it appears exactly once, in `db.rs`;
//!
//! and none of the first two may contain the words `REPLACE`, `IGNORE`, `CONFLICT`, `UPDATE`,
//! `DELETE`, `DROP`, `ALTER` or `UPSERT` — so no `INSERT OR REPLACE`, `REPLACE INTO`, `INSERT OR
//! IGNORE`, `ON CONFLICT`, `UPDATE`, `DELETE`, `DROP` or `ALTER` reaches the table from the app.
//! Anything else naming the table fails the pin: an unknown form blocks, it never passes.
//!
//! **What it reads** is exactly what `job_delete_pin_tests` reads (its `sql_texts`, the same lexer and
//! the same test-module detection): string literals only, comments skipped, a `concat!`'s literals
//! joined, the files of production `include_str!`s, whitespace escapes folded; then `normalized`
//! (lower case, SQL comments, quotes and brackets dropped, whitespace collapsed).
//!
//! **Not covered, and said so** (as for the delete pin; the triggers are the run-time guard):
//! - SQL assembled at run time where no literal names the table (a `format!` filling the table name
//!   from a variable *built* without the literal `si_codes`, a statement read from disk) — a literal
//!   `"si_codes"` used as a name is itself caught, being none of the three forms;
//! - the table name written with a non-whitespace escape (`si\x5fcodes`);
//! - `src-tauri/tests/` and every test module (they drop triggers on purpose, to measure them).
//!
//! **False positives, and said so:** a prose string naming the table (an error message saying
//! "si_codes …") fails the pin; reword it ("the SI code table"). So does a `#[path = "si_codes_….rs"]`
//! between `#[cfg(test)]` and `mod tests` (the attribute's literal sits before the test-module cut):
//! the modules' tests live in `commands/si_codes/tests.rs` and `commands/si_codes_store/tests.rs`.

use std::collections::BTreeSet;
use std::path::Path;

use crate::job_delete_pin_tests::{after_the_cut, cfg_test_modules, is_declared_test, normalized, rust_files, sql_texts};

/// The v30 schema, verbatim from `db::SI_CODES_V30_DDL` (compared after `normalized`).
const V30_DDL: &str = "CREATE TABLE IF NOT EXISTS si_codes (
        job_id      TEXT NOT NULL PRIMARY KEY,
        prefix      TEXT NOT NULL CHECK (length(prefix) BETWEEN 1 AND 8 AND prefix NOT GLOB '*[^A-Z0-9]*'),
        number      INTEGER NOT NULL CHECK (typeof(number) = 'integer' AND number >= 1 AND number <= 999999999),
        assigned_at TEXT NOT NULL,
        source      TEXT NOT NULL CHECK (source IN ('export', 'seed')),
        UNIQUE (prefix, number)
    );
    CREATE TRIGGER IF NOT EXISTS si_codes_no_update BEFORE UPDATE ON si_codes
    BEGIN
        SELECT RAISE(ABORT, 'si_codes is insert-only');
    END;
    CREATE TRIGGER IF NOT EXISTS si_codes_no_delete BEFORE DELETE ON si_codes
    BEGIN
        SELECT RAISE(ABORT, 'si_codes is insert-only');
    END;
    CREATE TRIGGER IF NOT EXISTS si_codes_no_conflict BEFORE INSERT ON si_codes
    WHEN EXISTS (SELECT 1 FROM si_codes WHERE job_id = NEW.job_id OR (prefix = NEW.prefix AND number = NEW.number))
    BEGIN
        SELECT RAISE(ABORT, 'si_codes conflict: job or code already assigned');
    END;";

/// The words no insert or select naming the table may contain.
const FORBIDDEN: [&str; 8] = ["replace", "ignore", "conflict", "update", "delete", "drop", "alter", "upsert"];

/// What a literal naming the table is.
#[derive(Debug, PartialEq, Eq)]
enum Form {
    Insert,
    Select,
    Ddl,
}

/// Whether `word` occurs in `text` as a whole word (`update`, not `updated_at`).
fn has_word(text: &str, word: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(ident) && !text[at + word.len()..].chars().next().is_some_and(ident)
    })
}

/// The form of one SQL text, `None` if it does not name the table, `Err` if it names it in any other
/// way than the three allowed.
fn classify(sql: &str) -> Option<Result<Form, String>> {
    let text = normalized(sql);
    if !text.contains("si_codes") {
        return None;
    }
    if text == normalized(V30_DDL) {
        return Some(Ok(Form::Ddl));
    }
    if let Some(word) = FORBIDDEN.iter().find(|w| has_word(&text, w)) {
        return Some(Err(format!("contains {word:?}: {text}")));
    }
    let form = if text.starts_with("insert into si_codes ") || text.starts_with("insert into si_codes(") {
        Form::Insert
    } else if text.starts_with("select ") {
        Form::Select
    } else {
        return Some(Err(format!("neither a plain insert, a select nor the v30 schema: {text}")));
    };
    Some(Ok(form))
}

/// The pin. NEGATIVE CONTROL: add a literal `"INSERT OR REPLACE INTO si_codes (job_id) VALUES (?1)"`
/// to any production function (e.g. `si_codes_store::insert_code`) → red at
/// `[ctl:si_pin_violation]`.
#[test]
fn every_sql_text_naming_si_codes_is_a_plain_insert_a_select_or_the_v30_schema() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src_dir, &mut files);
    assert!(files.len() > 50, "the scan found the sources: {}", files.len());
    let mut declared = BTreeSet::new();
    for file in &files {
        declared.extend(cfg_test_modules(file, &std::fs::read_to_string(file).unwrap()));
    }

    let (mut violations, mut problems, mut found) = (Vec::new(), Vec::new(), Vec::new());
    for file in files.iter().filter(|f| !is_declared_test(f, &declared)) {
        let src = std::fs::read_to_string(file).unwrap();
        assert!(after_the_cut(&src), "{}: code follows the `#[cfg(test)] mod tests` block, so the cut would hide it", file.display());
        let name = file.strip_prefix(&src_dir).unwrap().display().to_string();
        let (texts, unreadable) = sql_texts(&src, file.parent());
        problems.extend(unreadable.into_iter().map(|p| format!("{name}: {p}")));
        for text in texts {
            match classify(&text) {
                None => {}
                Some(Ok(form)) => found.push((name.clone(), form)),
                Some(Err(why)) => violations.push(format!("{name}: {why}")),
            }
        }
    }
    assert!(problems.is_empty(), "includes the scan cannot read (it would hide SQL):\n{}", problems.join("\n"));
    assert!(violations.is_empty(), "[ctl:si_pin_violation] SQL naming si_codes that is not a plain insert, a select or the v30 schema:\n{}", violations.join("\n"));

    // The scan saw what is there: the schema once, in db.rs; the one insert; the selects.
    let ddl: Vec<&String> = found.iter().filter(|(_, f)| *f == Form::Ddl).map(|(n, _)| n).collect();
    assert_eq!(ddl, ["db.rs"], "the v30 schema appears exactly once, in db.rs");
    assert!(found.iter().any(|(n, f)| n == "commands/si_codes_store.rs" && *f == Form::Insert), "the scan finds the insert: {found:?}");
    assert!(found.iter().any(|(_, f)| *f == Form::Select), "the scan finds a select: {found:?}");
}

/// The classifier's own tests, so a scan that classifies nothing cannot pass: every forbidden form,
/// spelled the ways the lexer normalises, and the allowed ones.
#[test]
fn the_classifier_refuses_every_form_but_insert_select_and_the_schema() {
    for sql in [
        "INSERT INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES (?1, ?2, ?3, datetime('now'), ?4)",
        "insert into \"si_codes\"(job_id) values (?1)",
        "INSERT INTO [si_codes] (job_id) SELECT id FROM jobs",
    ] {
        assert_eq!(classify(sql), Some(Ok(Form::Insert)), "{sql}");
    }
    for sql in ["SELECT job_id FROM si_codes", "select max(number) from si_codes where prefix = ?1", "SELECT 1 FROM si_codes -- a comment"] {
        assert_eq!(classify(sql), Some(Ok(Form::Select)), "{sql}");
    }
    assert_eq!(classify(V30_DDL), Some(Ok(Form::Ddl)));
    for sql in [
        "INSERT OR REPLACE INTO si_codes (job_id) VALUES (?1)",
        "insert or replace into si_codes values (1)",
        "REPLACE INTO si_codes (job_id) VALUES (?1)",
        "INSERT OR IGNORE INTO si_codes (job_id) VALUES (?1)",
        "INSERT INTO si_codes (job_id) VALUES (?1) ON CONFLICT DO NOTHING",
        "INSERT INTO si_codes (job_id) VALUES (?1) ON CONFLICT(job_id) DO UPDATE SET number = 2",
        "UPDATE si_codes SET number = 2",
        "UPDATE OR REPLACE si_codes SET number = 2",
        "DELETE FROM si_codes",
        "DELETE /* purge */ FROM si_codes",
        "DROP TABLE si_codes",
        "DROP TRIGGER si_codes_no_conflict",
        "ALTER TABLE si_codes ADD COLUMN x TEXT",
        "SELECT 1; DELETE FROM si_codes",
        "CREATE TRIGGER IF NOT EXISTS si_codes_no_update BEFORE UPDATE ON si_codes BEGIN SELECT 1; END;",
        "INSERT INTO main.si_codes (job_id) VALUES (?1)",
        "si_codes",
        "the si_codes table refused it",
    ] {
        assert!(matches!(classify(sql), Some(Err(_))), "{sql} must be refused: {:?}", classify(sql));
    }
    // A schema one character off is no schema: a trigger dropped from the copy is refused, not passed.
    let without_conflict = V30_DDL.split("CREATE TRIGGER IF NOT EXISTS si_codes_no_conflict").next().unwrap();
    assert!(matches!(classify(without_conflict), Some(Err(_))), "a partial schema is refused");
    assert_eq!(classify("SELECT id FROM jobs"), None, "a text that does not name the table is not classified");
    assert!(has_word("x update y", "update") && !has_word("updated_at", "update") && !has_word("no_update", "update"));
}
