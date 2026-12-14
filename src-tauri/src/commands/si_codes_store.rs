//! Stable SI codes — the DATABASE SIDE (ADR-021 B12 amendment, item 2): read the code table, assign
//! new codes in one transaction, and seed it from a study's `INDEX.csv` (`import_si_codes`). The
//! rules themselves are the pure core, `commands::si_codes`.
//!
//! **Insert-only.** Every write here is the one plain `INSERT` of [`insert_code`]; the table's
//! triggers (schema v30) abort an UPDATE, a DELETE and any insert whose job or code is already
//! present, and `si_codes_pin_tests` keeps every literal statement naming the table a plain insert, a
//! select or the v30 schema. Idempotence ("this row is already there") is an explicit read before
//! the insert, never a conflict clause.
//!
//! **One `BEGIN IMMEDIATE` per write.** The assignment and the seed each read the table, decide and
//! insert inside one immediate transaction, so a refusal or a failure half-way leaves no row, and a
//! second process writing at the same time gets `SQLITE_BUSY` (loud) instead of a stale read.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::commands::settings::DbState;
use crate::commands::si_codes::{is_codable, plan_new_codes, NewCode, Prefix, SiCode, SiUnit, StoredCode};
use crate::commands::si_export_run::claim_si_run;
use crate::csv::{parse_records, strip_bom};
use crate::error::AppError;
use crate::mcp::grant::begin_immediate;

/// The largest seed file read (item 2: ≤ 16 MB). The bundle's `INDEX.csv` is ≈ 0.2 MB for 609 jobs.
pub const SEED_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// How many problems a refused seed names.
const PROBLEMS_SHOWN: usize = 10;

/// Who wrote a row: the SI export or the seed import (the v30 `source` CHECK).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSource {
    Export,
    Seed,
}

impl CodeSource {
    fn as_str(self) -> &'static str {
        match self {
            CodeSource::Export => "export",
            CodeSource::Seed => "seed",
        }
    }
}

/// Every stored code, with whether its job still exists, by prefix and number.
pub(crate) fn read_stored_codes(conn: &Connection) -> Result<Vec<StoredCode>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT c.job_id, c.prefix, c.number, EXISTS (SELECT 1 FROM jobs j WHERE j.id = c.job_id) \
         FROM si_codes c ORDER BY c.prefix, c.number",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?)))?;
    let mut stored = Vec::new();
    for row in rows {
        let (job_id, prefix, number, job_exists) = row?;
        // The v30 CHECKs make this unreachable; a row that fails it is reported, not guessed at.
        let code = Prefix::exact(&prefix)
            .zip(u32::try_from(number).ok())
            .and_then(|(p, n)| SiCode::new(p, n))
            .ok_or_else(|| AppError::Internal(format!("stored code {prefix:?}-{number} of job {job_id} breaks the v30 rule")))?;
        stored.push(StoredCode { job_id, code, job_exists });
    }
    Ok(stored)
}

/// The one write of a code: a plain insert, stamped with SQLite's `datetime('now')` (UTC).
fn insert_code(conn: &Connection, job_id: &str, code: &SiCode, source: CodeSource) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO si_codes (job_id, prefix, number, assigned_at, source) VALUES (?1, ?2, ?3, datetime('now'), ?4)",
        params![job_id, code.prefix().as_str(), code.number(), source.as_str()],
    )?;
    Ok(())
}

/// Assign codes to every codable job of `units` that has none (item 2, Assignment), in one
/// `BEGIN IMMEDIATE` transaction: read the stored codes inside it, re-validate the prefixes
/// ([`plan_new_codes`]), check each job to be coded still exists, then insert in folder order with
/// `source = 'export'`. Any refusal or failure rolls everything back. `units` are read by the caller
/// under the same `DbState` lock (the SI export holds it across the read and this call).
pub(crate) fn assign_si_codes_conn(
    conn: &Connection,
    units: &[SiUnit],
    prefixes: &BTreeMap<String, String>,
    new_prefixes: &[String],
) -> Result<Vec<NewCode>, AppError> {
    let tx = begin_immediate(conn)?;
    let stored = read_stored_codes(&tx)?;
    let codes = plan_new_codes(units, &stored, prefixes, new_prefixes)?;
    for new in &codes {
        let status: Option<String> = tx.query_row("SELECT status FROM jobs WHERE id = ?1", [&new.job_id], |r| r.get(0)).optional()?;
        match status {
            None => return Err(AppError::Conflict(format!("job {} is no longer in the database; run the export again", new.job_id))),
            Some(s) if !is_codable(&s) => return Err(AppError::Conflict(format!("job {} is a draft and cannot be coded", new.job_id))),
            Some(_) => {}
        }
        let code = SiCode::parse_canonical(&new.code).ok_or_else(|| AppError::Internal(format!("planned code {} is not canonical", new.code)))?;
        insert_code(&tx, &new.job_id, &code, CodeSource::Export)?;
    }
    tx.commit()?;
    Ok(codes)
}

// --- the seed import (item 2, Seeding) -------------------------------------------------------------

/// What a seed did (or, with `dry_run`, would do).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SeedReport {
    /// Rows inserted, the reserved ones included.
    pub inserted: usize,
    /// Rows already stored exactly as the file has them.
    pub unchanged: usize,
    /// The jobs not in the database whose codes were inserted as reserved rows (permanent: the code
    /// is never issued again). The dialog asks before the real run when this is not empty.
    pub reserved_missing_jobs: Vec<String>,
    /// The file's prefixes whose existing jobs, after the import, sit under more than one project
    /// root (a top-level group); ungrouped jobs are under no root.
    pub prefixes_spanning_roots: Vec<String>,
}

/// One data line of the file, checked: its line number, its code and its job.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SeedRow {
    line: usize,
    code: SiCode,
    job_id: String,
}

/// Why a seed is refused. Each names its line (1-based, the header is line 1).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum SeedProblem {
    #[error("{0}")]
    Csv(String),
    #[error("the file has no header row")]
    NoHeader,
    #[error("the header row needs exactly one {0:?} column")]
    Header(&'static str),
    #[error("line {line}: {found} fields, the header has {expected}")]
    FieldCount { line: usize, found: usize, expected: usize },
    #[error("line {line}: code {code:?} is not a canonical code (PREFIX-NNN: 1-8 of A-Z 0-9, then 3-9 digits, no extra leading zero, not 000)")]
    BadCode { line: usize, code: String },
    #[error("line {line}: job_id {job_id:?} is not a lower-case hyphenated UUID")]
    BadJobId { line: usize, job_id: String },
    #[error("line {line}: job {job_id} is listed again (first on line {first})")]
    JobTwice { line: usize, job_id: String, first: usize },
    #[error("line {line}: code {code} is listed again (first on line {first})")]
    CodeTwice { line: usize, code: SiCode, first: usize },
    #[error("line {line}: job {job_id} already has code {stored}, not {code}")]
    JobHasOtherCode { line: usize, job_id: String, stored: SiCode, code: SiCode },
    #[error("line {line}: code {code} is already held by job {holder}")]
    CodeHeld { line: usize, code: SiCode, holder: String },
    #[error("line {line}: job {job_id} is a draft, and a draft is never coded")]
    Draft { line: usize, job_id: String },
}

/// A refusal naming the first [`PROBLEMS_SHOWN`] problems.
fn refused(problems: &[SeedProblem]) -> AppError {
    let shown: Vec<String> = problems.iter().take(PROBLEMS_SHOWN).map(ToString::to_string).collect();
    let more = problems.len().saturating_sub(PROBLEMS_SHOWN);
    let tail = if more > 0 { format!("; and {more} more") } else { String::new() };
    AppError::Invalid(format!("the code import was refused, nothing was written ({} problem(s)): {}{tail}", problems.len(), shown.join("; ")))
}

/// Whether `s` is a canonical lower-case hyphenated UUID (`8-4-4-4-12` of `[0-9a-f]`).
fn is_canonical_uuid(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_digit() || (b'a'..=b'f').contains(&b) })
}

/// Read a seed file: at most [`SEED_MAX_BYTES`], UTF-8. The size is checked before reading and
/// again on what was read (a file growing meanwhile).
pub(crate) fn read_seed_file(path: &Path) -> Result<String, AppError> {
    let file = std::fs::File::open(path)?;
    let too_big = || AppError::Invalid(format!("{} is larger than 16 MB; an INDEX.csv is far smaller — is it the right file?", path.display()));
    if file.metadata()?.len() > SEED_MAX_BYTES {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    file.take(SEED_MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > SEED_MAX_BYTES {
        return Err(too_big());
    }
    String::from_utf8(bytes).map_err(|e| AppError::Invalid(format!("{} is not UTF-8 text: {e}", path.display())))
}

/// Parse and check the file on its own (no database): the header, every line's code and job id,
/// nothing listed twice. All problems are collected, in line order.
fn parse_seed(text: &str) -> Result<Vec<SeedRow>, Vec<SeedProblem>> {
    let records = parse_records(strip_bom(text)).map_err(|e| vec![SeedProblem::Csv(e.to_string())])?;
    let mut records = records.into_iter();
    let header = records.next().ok_or_else(|| vec![SeedProblem::NoHeader])?;
    let names: Vec<&str> = header.fields.iter().map(|f| f.trim_ascii()).collect();
    let column = |name: &'static str| match names.iter().filter(|n| **n == name).count() {
        1 => names.iter().position(|n| *n == name).ok_or(SeedProblem::Header(name)),
        _ => Err(SeedProblem::Header(name)),
    };
    let (code_at, job_at) = match (column("code"), column("job_id")) {
        (Ok(c), Ok(j)) => (c, j),
        (c, j) => return Err([c.err(), j.err()].into_iter().flatten().collect()),
    };

    let (mut rows, mut problems) = (Vec::new(), Vec::new());
    let mut job_first: HashMap<String, usize> = HashMap::new();
    let mut code_first: HashMap<SiCode, usize> = HashMap::new();
    for record in records {
        let line = record.line;
        if record.fields.len() != names.len() {
            problems.push(SeedProblem::FieldCount { line, found: record.fields.len(), expected: names.len() });
            continue;
        }
        let (code_text, job_id) = (record.fields[code_at].trim_ascii(), record.fields[job_at].trim_ascii());
        let code = SiCode::parse_canonical(code_text);
        if code.is_none() {
            problems.push(SeedProblem::BadCode { line, code: code_text.to_string() });
        }
        if !is_canonical_uuid(job_id) {
            problems.push(SeedProblem::BadJobId { line, job_id: job_id.to_string() });
            continue;
        }
        let Some(code) = code else { continue };
        if let Some(&first) = job_first.get(job_id) {
            problems.push(SeedProblem::JobTwice { line, job_id: job_id.to_string(), first });
        } else {
            job_first.insert(job_id.to_string(), line);
        }
        if let Some(&first) = code_first.get(&code) {
            problems.push(SeedProblem::CodeTwice { line, code: code.clone(), first });
        } else {
            code_first.insert(code.clone(), line);
        }
        rows.push(SeedRow { line, code, job_id: job_id.to_string() });
    }
    if problems.is_empty() {
        Ok(rows)
    } else {
        Err(problems)
    }
}

/// The project root (top-level group) of every group, by a bounded upward walk (a cycle cannot
/// loop: the walk stops after as many steps as there are groups).
fn group_roots(conn: &Connection) -> Result<HashMap<String, String>, AppError> {
    let mut stmt = conn.prepare("SELECT id, parent_id FROM groups")?;
    let parent: HashMap<String, Option<String>> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let mut roots = HashMap::new();
    for id in parent.keys() {
        let mut at = id;
        for _ in 0..parent.len() {
            match parent.get(at) {
                Some(Some(up)) if parent.contains_key(up) => at = up,
                _ => break,
            }
        }
        roots.insert(id.clone(), at.clone());
    }
    Ok(roots)
}

/// Import the codes of a study's `INDEX.csv` text (item 2, Seeding), atomically: either every line
/// is valid and every new row is inserted, or nothing is written and the refusal names the first
/// ten problems. A line identical to a stored row is unchanged (read first, never a conflict
/// clause); a job not in the database is inserted anyway as a reserved row and reported; a draft is
/// refused. The prefix rule is not applied: the seed records what was already cited. With `dry_run`
/// everything is checked and reported, and nothing is written.
pub(crate) fn seed_conn(conn: &Connection, text: &str, dry_run: bool) -> Result<SeedReport, AppError> {
    let rows = parse_seed(text).map_err(|problems| refused(&problems))?;
    let tx = begin_immediate(conn)?;

    let stored = read_stored_codes(&tx)?;
    let code_of: HashMap<&str, &SiCode> = stored.iter().map(|s| (s.job_id.as_str(), &s.code)).collect();
    let holder_of: HashMap<&SiCode, &str> = stored.iter().map(|s| (&s.code, s.job_id.as_str())).collect();
    let jobs: HashMap<String, (String, Option<String>)> = {
        let mut stmt = tx.prepare("SELECT id, status, group_id FROM jobs")?;
        let all = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<Result<_, _>>()?;
        all
    };

    let (mut problems, mut to_insert, mut unchanged, mut reserved) = (Vec::new(), Vec::new(), 0, Vec::new());
    for row in &rows {
        let (line, job_id, code) = (row.line, row.job_id.as_str(), &row.code);
        if let Some(stored) = code_of.get(job_id) {
            if *stored == code {
                unchanged += 1;
            } else {
                problems.push(SeedProblem::JobHasOtherCode { line, job_id: job_id.to_string(), stored: (*stored).clone(), code: code.clone() });
            }
        } else if let Some(holder) = holder_of.get(code) {
            problems.push(SeedProblem::CodeHeld { line, code: code.clone(), holder: holder.to_string() });
        } else {
            match jobs.get(job_id) {
                Some((status, _)) if !is_codable(status) => problems.push(SeedProblem::Draft { line, job_id: job_id.to_string() }),
                Some(_) => to_insert.push(row),
                None => {
                    reserved.push(job_id.to_string());
                    to_insert.push(row);
                }
            }
        }
    }
    if !problems.is_empty() {
        return Err(refused(&problems));
    }

    // Which project roots each of the file's prefixes spans once the new rows are in.
    let roots = group_roots(&tx)?;
    let file_prefixes: BTreeSet<&Prefix> = rows.iter().map(|r| r.code.prefix()).collect();
    let after = stored.iter().map(|s| (s.code.prefix(), s.job_id.as_str())).chain(to_insert.iter().map(|r| (r.code.prefix(), r.job_id.as_str())));
    let mut spans: BTreeMap<&Prefix, BTreeSet<&str>> = BTreeMap::new();
    for (prefix, job_id) in after.filter(|(p, _)| file_prefixes.contains(p)) {
        if let Some(root) = jobs.get(job_id).and_then(|(_, group)| group.as_ref()).and_then(|g| roots.get(g)) {
            spans.entry(prefix).or_default().insert(root.as_str());
        }
    }
    let prefixes_spanning_roots = spans.into_iter().filter(|(_, r)| r.len() > 1).map(|(p, _)| p.to_string()).collect();

    if !dry_run {
        for row in &to_insert {
            insert_code(&tx, &row.job_id, &row.code, CodeSource::Seed)?;
        }
        tx.commit()?;
    }
    Ok(SeedReport { inserted: to_insert.len(), unchanged, reserved_missing_jobs: reserved, prefixes_spanning_roots })
}

/// Import stable SI codes from a study's `INDEX.csv` (ADR-021 B12 amendment, item 2). The dialog
/// runs it with `dry_run = true` first and asks before the real run when reserved rows would be
/// written. The file is read before the database lock is taken. Runs off the IPC thread; refused
/// while another SI export or code import runs (`si_export_run::claim_si_run`, one shared flag).
#[tauri::command]
pub async fn import_si_codes(app: AppHandle, csv_path: String, dry_run: bool) -> Result<SeedReport, AppError> {
    let guard = claim_si_run()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let text = read_seed_file(Path::new(&csv_path))?;
        let db = app.state::<DbState>();
        let conn = db.lock()?;
        seed_conn(&conn, &text, dry_run)
    })
    .await
    .map_err(|e| AppError::Internal(format!("code import: the background task failed: {e}")))?
}

#[cfg(test)]
mod tests;
