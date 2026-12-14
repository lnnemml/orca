//! The SI export's post-conditions (ADR-021 B12 amendment, item 10; rule #9): every written file is
//! read back and compared, in our terms, with the facts it was written from, and the snapshot is
//! compared with a fresh read of the database (N-MED-3). Each check fails loudly with what differs.
//!
//! What the file checks catch is a **writer-side** error — a column in the wrong place, a number
//! rounded, a quote or a line end wrong, a geometry written in other units or order, a file missing
//! or extra. A unit missed at the parser boundary would sit on both sides; that guard stays the
//! readers' own post-condition (rule #11).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::commands::export::{check_copied_files, JobCopy};
use crate::commands::si_codes::SiCode;
use crate::commands::si_export::classify::{qualifies, StoredView};
use crate::commands::si_export::layout::{dirs_by_parent, FolderTree};
use crate::commands::si_export::manifest::{ManifestResultsV2, ManifestV2, SI_NOTES};
use crate::commands::si_export::plan::{JobFacts, Placement, SiResultRow, SiSnapshot};
use crate::commands::si_export::text::{formula_guard, unescape_line_value, BOM, INDEX_COLUMNS};
use crate::csv::{parse_records, records_end_in_crlf};

/// The largest distance between a written and a stored coordinate, Å: `{:.8}` rounds by at most
/// 5e-9 Å, so a writer that converts units, swaps axes or drops digits is far outside it.
pub const XYZ_TOLERANCE_ANG: f64 = 1e-8;

/// The database side of an export: the codes, which jobs exist, and the results rows.
#[derive(Debug, Clone, PartialEq)]
pub struct DbSide {
    pub codes: BTreeMap<String, SiCode>,
    pub existing: BTreeSet<String>,
    pub results: BTreeMap<String, SiResultRow>,
}

/// N-MED-3: the files describe `written`, the snapshot read under the lock; `now` is the database
/// re-read under the lock after the copy. Any difference — a job deleted, a code different, a results
/// row added, removed or re-parsed — fails, naming the first job that differs.
pub fn compare_db_side(written: &DbSide, now: &DbSide) -> Result<(), String> {
    let differ = |what: &str, job: &str| Err(format!("{what} of job {job} changed while the export was written; run it again"));
    for job in written.existing.union(&now.existing) {
        if written.existing.contains(job) != now.existing.contains(job) {
            return differ("the existence", job);
        }
    }
    for job in written.codes.keys().chain(now.codes.keys()) {
        if written.codes.get(job) != now.codes.get(job) {
            return differ("the code", job);
        }
    }
    for job in written.results.keys().chain(now.results.keys()) {
        if written.results.get(job) != now.results.get(job) {
            return differ("the results row", job);
        }
    }
    Ok(())
}

/// Whether `field` is `source` written by [`crate::commands::si_export::text::number`]: it parses back
/// bit-identical, and it is `empty` iff the source is NULL.
fn same_number(field: &str, source: Option<f64>, empty: &str) -> bool {
    match source {
        None => field == empty,
        Some(x) => field.parse::<f64>().is_ok_and(|y| y.to_bits() == x.to_bits()),
    }
}

fn same_integer(field: &str, source: Option<i64>, empty: &str) -> bool {
    match source {
        None => field == empty,
        Some(n) => field.parse::<i64>() == Ok(n),
    }
}

fn same_bool(field: &str, source: Option<bool>) -> bool {
    match source {
        None => field.is_empty(),
        Some(b) => field == if b { "true" } else { "false" },
    }
}

/// The free-text columns compared with the formula guard applied (item 5), by name.
const GUARDED_NAMES: [&str; 3] = ["title", "group", "method"];

/// The value under the column `name`, found **by the name the file itself carries** (`names`: the
/// header, or the JOB_INFO keys) — never by position. An error when `name` is absent or repeated.
pub(crate) fn by_name<'a>(names: &[String], values: &'a [String], name: &str) -> Result<&'a str, String> {
    let mut at = names.iter().enumerate().filter(|(_, n)| n.as_str() == name).map(|(i, _)| i);
    match (at.next(), at.next()) {
        (Some(i), None) => values.get(i).map(String::as_str).ok_or_else(|| format!("column {name} has no value")),
        _ => Err(format!("column {name} is not named exactly once")),
    }
}

/// Compare one written row (`INDEX.csv` or `JOB_INFO.txt`) with its facts, **reading each value by
/// the column name the file itself carries** (`names`: the header, or the JOB_INFO keys). The names
/// are spelled here, independently of [`INDEX_COLUMNS`], so a label written over the wrong column
/// (`G_Eh` over the enthalpy) fails at run time instead of agreeing with the constant that wrote it
/// (Part A verifier MED-1). `guarded`: the free-text columns compare with the formula guard applied
/// to the source. `files`: the count of copied files (`None` when the job has no directory).
pub(crate) fn check_row(names: &[String], values: &[String], facts: &JobFacts, files: Option<usize>, guarded: bool) -> Result<(), String> {
    if values.len() != names.len() || names.len() != INDEX_COLUMNS.len() {
        return Err(format!("{} fields under {} names, not {}", values.len(), names.len(), INDEX_COLUMNS.len()));
    }
    let mut seen = HashSet::new();
    let value = |name: &str| by_name(names, values, name);
    let text = |name: &str, source: String| if guarded && GUARDED_NAMES.contains(&name) { formula_guard(&source) } else { source };
    let expect_text = [
        ("code", facts.code.as_ref().map(ToString::to_string).unwrap_or_default()),
        ("job_id", facts.job_id.clone()),
        ("title", facts.title.clone()),
        ("group", facts.group()),
        ("status", facts.status.clone()),
        ("method", facts.method.clone()),
        ("constrained", facts.constrained.to_string()),
        ("kind", facts.kind.map(|k| k.as_str().to_string()).unwrap_or_default()),
        ("created_utc", facts.created_utc.clone()),
        ("completed_utc", facts.completed_utc.clone().unwrap_or_default()),
        ("path", facts.placement.dir().unwrap_or_default().to_string()),
    ];
    for (name, source) in expect_text {
        let want = text(name, source);
        let written = value(name)?;
        seen.insert(name);
        if written != want {
            return Err(format!("column {name}: written {written:?}, the source says {want:?}"));
        }
    }
    let numbers = [("E_Eh", facts.e_eh), ("G_Eh", facts.g_eh), ("H_Eh", facts.h_eh), ("ZPE_Eh", facts.zpe_eh), ("T_K", facts.t_k)];
    for (name, source) in numbers {
        let written = value(name)?;
        seen.insert(name);
        if !same_number(written, source, "") {
            return Err(format!("column {name}: written {written:?} does not read back bit-identical to {source:?}"));
        }
    }
    let (n_imag, converged, files_written) = (value("n_imag")?, value("converged")?, value("files")?);
    seen.extend(["n_imag", "converged", "files"]);
    if !same_integer(n_imag, facts.n_imag, "") {
        return Err(format!("column n_imag: written {n_imag:?}, the source says {:?}", facts.n_imag));
    }
    if !same_bool(converged, facts.converged) {
        return Err(format!("column converged: written {converged:?}, the source says {:?}", facts.converged));
    }
    if !same_integer(files_written, files.map(|n| n as i64), "") {
        return Err(format!("column files: written {files_written:?}, {files:?} were copied"));
    }
    if seen.len() != names.len() {
        return Err(format!("{} columns checked of {}", seen.len(), names.len()));
    }
    Ok(())
}

/// The copy's count for a job with a directory.
fn files_of(facts: &JobFacts, copies: &HashMap<String, JobCopy>) -> Result<Option<usize>, String> {
    match facts.placement {
        Placement::Dir(_) => copies
            .get(&facts.job_id)
            .map(|c| Some(c.copied.len()))
            .ok_or_else(|| format!("job {} has a directory but no copy outcome", facts.job_id)),
        _ => Ok(None),
    }
}

/// `INDEX.csv` read back (item 10): a BOM, every record ended by CRLF, RFC 4180; the header exact;
/// one row per codable job, in folder order; codes unique; `path` empty iff the job has no directory,
/// else an existing directory named `{code}_…`; every column equal to its source.
pub fn check_index(root: &Path, facts: &[JobFacts], copies: &HashMap<String, JobCopy>) -> Result<(), String> {
    let text = std::fs::read_to_string(root.join("INDEX.csv")).map_err(|e| format!("INDEX.csv cannot be read: {e}"))?;
    let body = text.strip_prefix(BOM).ok_or("INDEX.csv does not start with a byte-order mark")?;
    records_end_in_crlf(body).map_err(|e| format!("INDEX.csv: {e}"))?;
    let records = parse_records(body).map_err(|e| format!("INDEX.csv is not RFC 4180: {e}"))?;
    let (header, rows) = records.split_first().ok_or("INDEX.csv is empty")?;
    if header.fields != INDEX_COLUMNS {
        return Err(format!("INDEX.csv header is {:?}", header.fields));
    }
    let coded: Vec<&JobFacts> = facts.iter().filter(|f| f.placement != Placement::Draft).collect();
    if rows.len() != coded.len() {
        return Err(format!("INDEX.csv has {} rows for {} codable jobs", rows.len(), coded.len()));
    }
    let mut codes = HashSet::new();
    for (row, f) in rows.iter().zip(coded) {
        let at = |e: String| format!("INDEX.csv line {} (job {}): {e}", row.line, f.job_id);
        check_row(&header.fields, &row.fields, f, files_of(f, copies)?, true).map_err(at)?;
        // By the header's own name, as `check_row` reads (Part B verifier LOW-4).
        let code = by_name(&header.fields, &row.fields, "code").map_err(at)?;
        if !codes.insert(code.to_string()) {
            return Err(at(format!("code {code} appears twice")));
        }
        if let Placement::Dir(path) = &f.placement {
            let leaf = path.rsplit('/').next().unwrap_or(path);
            if !root.join(path).is_dir() || !leaf.starts_with(&format!("{code}_")) {
                return Err(at(format!("path {path:?} is not an existing directory named after code {code}")));
            }
        }
    }
    Ok(())
}

/// Every `JOB_INFO.txt` read back (item 10): the [`INDEX_COLUMNS`] keys in order, each value equal to
/// its source (unguarded).
pub fn check_job_infos(root: &Path, facts: &[JobFacts], copies: &HashMap<String, JobCopy>) -> Result<(), String> {
    for f in facts {
        let Placement::Dir(path) = &f.placement else { continue };
        let file = root.join(path).join("JOB_INFO.txt");
        let at = |e: String| format!("{}: {e}", file.display());
        let text = std::fs::read_to_string(&file).map_err(|e| at(e.to_string()))?;
        let body = text.strip_suffix('\n').ok_or_else(|| at("does not end in a line break".into()))?;
        let (mut keys, mut values) = (Vec::new(), Vec::new());
        for (line, key) in body.split('\n').zip(INDEX_COLUMNS.iter().chain(std::iter::repeat(&"(none)"))) {
            let (k, v) = line.split_once(": ").ok_or_else(|| at(format!("{line:?} is not `key: value`")))?;
            if k != *key {
                return Err(at(format!("key {k:?} where {key:?} belongs")));
            }
            keys.push(k.to_string());
            values.push(unescape_line_value(v).ok_or_else(|| at(format!("{v:?} has a bad escape")))?);
        }
        check_row(&keys, &values, f, files_of(f, copies)?, false).map_err(at)?;
    }
    Ok(())
}

/// Whether an xyz line 2 says exactly what `facts` say (item 10).
fn check_line2(line: &str, facts: &JobFacts) -> Result<(), String> {
    let tokens: Vec<&str> = line.split(' ').collect();
    let &[code, job, unit, kind, constrained, e, g, n_imag] = tokens.as_slice() else {
        return Err(format!("line 2 {line:?} does not have the 8 fields"));
    };
    let want_code = facts.code.as_ref().map(ToString::to_string).unwrap_or_default();
    let want_kind = facts.kind.map(|k| k.as_str()).unwrap_or("NA");
    let ok = code == want_code
        && job == format!("job:{}", facts.job_id)
        && unit == "(Å)"
        && kind == format!("kind={want_kind}")
        && constrained == format!("constrained={}", facts.constrained)
        && e.strip_prefix("E_Eh=").is_some_and(|v| same_number(v, facts.e_eh, "NA"))
        && g.strip_prefix("G_Eh=").is_some_and(|v| same_number(v, facts.g_eh, "NA"))
        && n_imag.strip_prefix("n_imag=").is_some_and(|v| same_integer(v, facts.n_imag, "NA"));
    if ok {
        Ok(())
    } else {
        Err(format!("line 2 {line:?} does not match the source"))
    }
}

/// The stored view of a job of the snapshot, read again from its `data_json` (the post-conditions do
/// not take it from the facts they check).
fn stored_view(snapshot: &SiSnapshot, job_id: &str) -> Result<Option<StoredView>, String> {
    snapshot.results.get(job_id).map(|r| StoredView::parse(&r.data_json)).transpose().map_err(|e| format!("job {job_id}: {e}"))
}

/// `SI_geometries/` read back (item 10): exactly one file per qualifying job and no other — whether a
/// job qualifies is decided **again here**, by `qualifies` on the snapshot's own rows, not taken from
/// the facts the files were written from (Part A verifier LOW-1); each file's atom count, line 2,
/// element order and every coordinate within [`XYZ_TOLERANCE_ANG`] of the stored `final_geometry`,
/// also read again from the snapshot.
pub fn check_geometries(root: &Path, facts: &[JobFacts], snapshot: &SiSnapshot) -> Result<(), String> {
    for f in facts {
        let job = &snapshot.jobs[f.job];
        let view = stored_view(snapshot, &job.id)?;
        let qualifying = qualifies(&job.status, &job.input_content, view.as_ref());
        if qualifying != f.geometry.is_some() {
            let has = if f.geometry.is_some() { "has an xyz" } else { "has no xyz" };
            return Err(format!("job {} {has}, but by its stored result it {} qualify for SI_geometries", job.id, if qualifying { "does" } else { "does not" }));
        }
    }
    let dir = root.join("SI_geometries");
    let mut present = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("SI_geometries cannot be read: {e}"))? {
        let entry = entry.map_err(|e| format!("SI_geometries cannot be read: {e}"))?;
        present.insert(entry.file_name().to_string_lossy().into_owned());
    }
    let expected: BTreeSet<String> = facts.iter().filter_map(|f| f.geometry.as_ref().map(|(_, name)| name.clone())).collect();
    if present != expected {
        let extra: Vec<_> = present.difference(&expected).collect();
        let missing: Vec<_> = expected.difference(&present).collect();
        return Err(format!("SI_geometries holds {extra:?} that no qualifying job has, and lacks {missing:?}"));
    }
    for f in facts {
        let Some((_, name)) = &f.geometry else { continue };
        let at = |e: String| format!("SI_geometries/{name}: {e}");
        let stored = stored_view(snapshot, &f.job_id)?.and_then(|v| v.final_geometry);
        let geometry = stored.as_ref().ok_or_else(|| at("the snapshot holds no final geometry for this job".into()))?;
        let text = std::fs::read_to_string(dir.join(name)).map_err(|e| at(e.to_string()))?;
        let mut lines = text.lines();
        let count = lines.next().and_then(|l| l.parse::<usize>().ok());
        if count != Some(geometry.elements.len()) {
            return Err(at(format!("atom count {count:?}, the stored geometry has {}", geometry.elements.len())));
        }
        check_line2(lines.next().unwrap_or_default(), f).map_err(at)?;
        let atoms: Vec<&str> = lines.collect();
        if atoms.len() != geometry.elements.len() {
            return Err(at(format!("{} coordinate lines for {} atoms", atoms.len(), geometry.elements.len())));
        }
        for (i, (line, (element, stored))) in atoms.iter().zip(geometry.elements.iter().zip(&geometry.xyz_angstrom)).enumerate() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let written: Vec<f64> = fields.iter().skip(1).filter_map(|v| v.parse().ok()).collect();
            let close = written.len() == 3 && written.iter().zip(stored).all(|(w, s)| (w - s).abs() <= XYZ_TOLERANCE_ANG);
            if fields.len() != 4 || fields[0] != element || !close {
                return Err(at(format!("atom {} is {line:?}, the stored geometry has {element} {stored:?} Å", i + 1)));
            }
        }
    }
    Ok(())
}

/// The group directories (item 10, v2): unique per parent, and each exists.
pub fn check_group_dirs(root: &Path, tree: &FolderTree) -> Result<(), String> {
    for (parent, names) in dirs_by_parent(tree) {
        if names.iter().collect::<HashSet<_>>().len() != names.len() {
            return Err(format!("two group directories under folder {parent:?} share a name: {names:?}"));
        }
    }
    for folder in tree.folders.iter().skip(1) {
        if !root.join(&folder.rel_dir).is_dir() {
            return Err(format!("group directory {:?} is missing", folder.rel_dir));
        }
    }
    Ok(())
}

/// Two numbers equal within one unit in the last place, `None` only with `None`. The manifest is JSON
/// read back by `serde_json`, whose float parsing this does not trust to be correctly rounded (the
/// crate's `float_roundtrip` feature is off); a value from the wrong column or rounded on write is
/// many orders of magnitude further off.
fn same_json_number(written: Option<f64>, source: Option<f64>) -> bool {
    match (written, source) {
        (None, None) => true,
        (Some(w), Some(s)) => w.to_bits() == s.to_bits() || (w.is_finite() && s.is_finite() && w.signum() == s.signum() && w.to_bits().abs_diff(s.to_bits()) <= 1),
        _ => false,
    }
}

/// A manifest job's `results` against the snapshot's own row (Part A verifier LOW-2): present iff the
/// job has a `results` row; each value equal to the row's column, `temperature_k` and `converged` to
/// its `data_json`.
fn check_manifest_results(written: Option<&ManifestResultsV2>, snapshot: &SiSnapshot, job_id: &str) -> Result<(), String> {
    let (written, row) = match (written, snapshot.results.get(job_id)) {
        (None, None) => return Ok(()),
        (Some(w), Some(r)) => (w, r),
        (w, r) => return Err(format!("results is {} but the job {} a results row", if w.is_some() { "present" } else { "null" }, if r.is_some() { "has" } else { "has no" })),
    };
    let view = stored_view(snapshot, job_id)?;
    let numbers = [
        ("energy_eh", written.energy_eh, row.final_energy_eh),
        ("zpe_eh", written.zpe_eh, row.zpe_eh),
        ("enthalpy_h_eh", written.enthalpy_h_eh, row.enthalpy_h_eh),
        ("free_energy_g_eh", written.free_energy_g_eh, row.free_energy_g_eh),
        ("temperature_k", written.temperature_k, view.as_ref().and_then(StoredView::temperature_k)),
    ];
    for (name, w, source) in numbers {
        if !same_json_number(w, source) {
            return Err(format!("results.{name} is {w:?}, the stored row says {source:?}"));
        }
    }
    if written.imaginary_count != row.imaginary_count {
        return Err(format!("results.imaginary_count is {:?}, the stored row says {:?}", written.imaginary_count, row.imaginary_count));
    }
    let converged = view.as_ref().and_then(|v| v.converged);
    if written.converged != converged {
        return Err(format!("results.converged is {:?}, the stored row says {converged:?}", written.converged));
    }
    Ok(())
}

/// `manifest.json` read back as a `ManifestV2` (item 10): version 2 and the two notes; every job of
/// the export exactly once, in folder order, with its code, kind, `constrained` and directory;
/// `no_job_dir` and the `results` values against the snapshot's own rows; the directories unique;
/// each copied job's directory present with every included file at the byte count the copy
/// returned.
pub fn check_manifest(root: &Path, facts: &[JobFacts], copies: &HashMap<String, JobCopy>, snapshot: &SiSnapshot) -> Result<(), String> {
    let text = std::fs::read_to_string(root.join("manifest.json")).map_err(|e| format!("manifest.json cannot be read: {e}"))?;
    let manifest: ManifestV2 = serde_json::from_str(&text).map_err(|e| format!("manifest.json is not a ManifestV2: {e}"))?;
    if manifest.manifest_version != 2 || manifest.notes != SI_NOTES {
        return Err("manifest.json is not version 2 with the two SI notes".into());
    }
    let uuids: Vec<&str> = manifest.jobs.iter().map(|j| j.uuid.as_str()).collect();
    let wanted: Vec<&str> = facts.iter().map(|f| f.job_id.as_str()).collect();
    if uuids != wanted {
        return Err("manifest.json does not list every job of the export exactly once, in folder order".into());
    }
    let mut dirs = HashSet::new();
    for (job, f) in manifest.jobs.iter().zip(facts) {
        let at = |e: String| format!("manifest.json, job {}: {e}", f.job_id);
        let code = f.code.as_ref().map(ToString::to_string);
        let kind = f.kind.map(|k| k.as_str().to_string());
        if job.code != code || job.kind != kind || job.constrained != f.constrained {
            return Err(at("code, kind or constrained differ from the source".into()));
        }
        if job.exported_dir.as_deref() != f.placement.dir() || job.files.skipped_live != (f.placement == Placement::Live) {
            return Err(at("exported_dir or skipped_live differ from the source".into()));
        }
        let dirless = snapshot.jobs[f.job].job_dir.is_none();
        if job.files.no_job_dir != dirless {
            return Err(at(format!("files.no_job_dir is {}, the job's job_dir is {}", job.files.no_job_dir, if dirless { "NULL" } else { "set" })));
        }
        check_manifest_results(job.results.as_ref(), snapshot, &f.job_id).map_err(at)?;
        if let Some(dir) = &job.exported_dir {
            if !dirs.insert(dir.clone()) {
                return Err(at(format!("exported_dir {dir:?} is shared")));
            }
            let copy = copies.get(&f.job_id).ok_or_else(|| at("no copy outcome".into()))?;
            if !root.join(dir).is_dir() {
                return Err(at(format!("exported dir {dir:?} missing on disk")));
            }
            check_copied_files(&root.join(dir), &job.files.included, copy).map_err(at)?;
        }
    }
    Ok(())
}
