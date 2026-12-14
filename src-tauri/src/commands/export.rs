//! Export write-commands (unit 3.16). The FRONTEND builds the export content from the
//! already-loaded, already-parsed results (no re-parse) and picks a destination via the
//! native save dialog; these commands only **write** it. Rust owns file I/O (ADR-009).
//!
//! **Never into the app data directory (rule #3).** Job artifacts live under
//! `{data_dir}/orcastudio` — exports must not litter it. The save dialog defaults
//! elsewhere, and these commands additionally **refuse** any path inside that tree, so a
//! user who manually navigates there is stopped rather than corrupting a job dir.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use tauri::State;

use crate::commands::export_group::{
    build_manifest, build_selection_manifest, build_single_job_manifest, slugify, CopyMode,
    FailedFile, GroupMeta, GroupNode, JobRow, ManifestV1, ResultRow,
};
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::local_backend::path_is_within;
use crate::models::job::JobStatus;

/// The app's data directory, `{data_dir}/orcastudio` (`None` when the platform has no data dir).
pub(crate) fn app_data_root() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("orcastudio"))
}

/// The managed jobs root, `{data_dir}/orcastudio/jobs` — mirror of `local_backend`'s (rule #3 guard).
pub(crate) fn managed_jobs_root() -> PathBuf {
    app_data_root().map(|d| d.join("jobs")).unwrap_or_else(|| PathBuf::from("/nonexistent-jobs-root"))
}

/// Refuse to write anywhere under the app data dir (rule #3).
fn reject_if_in_data_dir(path: &Path) -> Result<(), AppError> {
    match app_data_root() {
        Some(app_root) => reject_if_under_app_root(path, &app_root),
        None => Ok(()),
    }
}

/// Refuse to write anywhere under `app_root` (rule #3) — [`reject_if_in_data_dir`] with the root
/// given, so a test can point it at a scratch directory.
pub(crate) fn reject_if_under_app_root(path: &Path, app_root: &Path) -> Result<(), AppError> {
    if path.starts_with(app_root) {
        return Err(AppError::Internal(
            "refusing to export into the app data directory — job artifacts live there \
             (rule #3); choose another location"
                .into(),
        ));
    }
    Ok(())
}

/// The inverted path guard (rule #3): refuse a destination inside the managed jobs root.
pub(crate) fn reject_if_in_jobs_root(jobs_root: &Path, dest_parent: &Path) -> Result<(), AppError> {
    if path_is_within(jobs_root, dest_parent) {
        return Err(AppError::Internal(
            "refusing to export into the managed jobs directory — canonical job artifacts \
             live there (rule #3); choose another location"
                .into(),
        ));
    }
    Ok(())
}

/// Write a UTF-8 text export (xyz / CSV) to `path`. `_db` keeps the command signature
/// uniform with the rest and reserves a hook for future per-job export logging.
#[tauri::command]
pub fn write_export_text(
    _db: State<'_, DbState>,
    path: String,
    content: String,
) -> Result<(), AppError> {
    let p = Path::new(&path);
    reject_if_in_data_dir(p)?;
    let mut f = std::fs::File::create(p)?;
    f.write_all(content.as_bytes())?;
    Ok(())
}

/// Write binary bytes (a PNG) to `path`. The frontend passes the PNG as a byte array.
#[tauri::command]
pub fn write_export_bytes(
    _db: State<'_, DbState>,
    path: String,
    bytes: Vec<u8>,
) -> Result<(), AppError> {
    let p = Path::new(&path);
    reject_if_in_data_dir(p)?;
    let mut f = std::fs::File::create(p)?;
    f.write_all(&bytes)?;
    Ok(())
}

// ===========================================================================
// Group export (ADR-021) — a PROJECTION of a job group onto a self-contained,
// human-readable, UUID-traceable directory tree + `manifest.json`. The canonical
// `<UUID>/` dirs and the SQLite rows are the source of truth and are NEVER touched:
// this reads them and WRITES a fresh copy elsewhere. The pure core (naming, the
// manifest shape, the curated allowlist) lives in `commands::export_group`; this is
// the impure wiring (DB reads, the dir listing, the copy, the post-condition).
// ===========================================================================

/// A job's columns needed to project it — the `JobRow` fields minus `present_files`
/// (filled from a dir listing) and `job_type` (no such column; always `None` in v1).
const JOB_EXPORT_COLUMNS: &str = "id, title, status, created_at, job_dir, group_id, \
     pathway_id, source_ensemble_job_id, source_conformer_index";

/// The source group plus ALL of its descendant sub-groups, as `GroupNode`s (mirrors the
/// bounded parent-walk of `commands::groups`, here walking DOWN by `parent_id`). The root
/// must exist ([`AppError::NotFound`] else). A `visited` set + a count bound make a
/// pre-existing corrupt cycle terminate rather than hang.
fn group_subtree(conn: &Connection, root_id: &str) -> Result<Vec<GroupNode>, AppError> {
    let root: Option<(String, String, Option<String>)> = conn
        .query_row(
            "SELECT id, name, parent_id FROM groups WHERE id = ?1",
            params![root_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (rid, rname, rparent) = root.ok_or_else(|| AppError::NotFound(format!("group {root_id}")))?;

    let total: i64 = conn.query_row("SELECT COUNT(*) FROM groups", [], |r| r.get(0))?;

    let mut nodes = vec![GroupNode { id: rid.clone(), name: rname, parent_id: rparent }];
    let mut visited: HashSet<String> = HashSet::from([rid.clone()]);
    let mut frontier = vec![rid];
    let mut guard: i64 = 0;
    while let Some(pid) = frontier.pop() {
        guard += 1;
        if guard > total + 1 {
            return Err(AppError::Internal(
                "group hierarchy is corrupt (cycle detected while collecting the subtree)".into(),
            ));
        }
        let mut stmt =
            conn.prepare("SELECT id, name, parent_id FROM groups WHERE parent_id = ?1")?;
        let children = stmt
            .query_map(params![pid], |r| {
                Ok(GroupNode { id: r.get(0)?, name: r.get(1)?, parent_id: r.get(2)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for child in children {
            if visited.insert(child.id.clone()) {
                frontier.push(child.id.clone());
                nodes.push(child);
            }
        }
    }
    Ok(nodes)
}

/// Every job whose `group_id` is in `group_ids` (a job lives in exactly one group —
/// ADR-019). `present_files` is filled afterwards from each `job_dir` listing.
fn jobs_in_groups(conn: &Connection, group_ids: &HashSet<String>) -> Result<Vec<JobRow>, AppError> {
    if group_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = group_ids.iter().cloned().collect();
    let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT {JOB_EXPORT_COLUMNS} FROM jobs WHERE group_id IN ({placeholders})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut jobs = stmt
        .query_map(params_from_iter(ids.iter()), |r| {
            Ok(JobRow {
                id: r.get(0)?,
                title: r.get(1)?,
                job_type: None, // no `job_type` column — honest null (ADR-021)
                status: r.get(2)?,
                created_at: r.get(3)?,
                job_dir: r.get(4)?,
                group_id: r.get(5)?,
                pathway_id: r.get(6)?,
                source_ensemble_job_id: r.get(7)?,
                source_conformer_index: r.get(8)?,
                present_files: Vec::new(),
                present_other: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for job in &mut jobs {
        fill_listing(job);
    }
    Ok(jobs)
}

/// Parsed-results rows for the given job ids (`final_energy_eh` → the manifest's
/// `energy_eh`). Jobs without a row simply have no entry — the manifest then carries
/// `results: null`, never a fabricated zero.
fn results_for_jobs(conn: &Connection, job_ids: &[String]) -> Result<Vec<ResultRow>, AppError> {
    if job_ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = job_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT job_id, final_energy_eh, imaginary_count, zpe_eh, enthalpy_h_eh, free_energy_g_eh \
         FROM results WHERE job_id IN ({placeholders})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(job_ids.iter()), |r| {
            Ok(ResultRow {
                job_id: r.get(0)?,
                energy_eh: r.get(1)?,
                imaginary_count: r.get(2)?,
                zpe_eh: r.get(3)?,
                enthalpy_h_eh: r.get(4)?,
                free_energy_g_eh: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// What a job directory holds, directly (no recursion): the leaf names of its regular files, and
/// its other entries — a subdirectory as `name/`, anything else non-regular (a symlink, a socket)
/// by its bare name (ADR-021 B12 amendment, item 7: recorded in `files.omitted`, never dropped).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct DirListing {
    pub files: Vec<String>,
    pub other: Vec<String>,
}

/// List `dir` (see [`DirListing`]). Best-effort: a missing/unreadable dir yields an empty listing —
/// the copy then checks the directory itself ([`copy_job_files`]), so a terminal job's missing dir
/// still fails the export.
pub(crate) fn list_present_files(dir: &Path) -> DirListing {
    let mut listing = DirListing::default();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
            match entry.file_type() {
                Ok(t) if t.is_file() => listing.files.push(name),
                Ok(t) if t.is_dir() => listing.other.push(format!("{name}/")),
                _ => listing.other.push(name),
            }
        }
    }
    listing
}

/// Fill a job row's listing from its `job_dir` (a draft/never-run job has none: nothing listed).
fn fill_listing(job: &mut JobRow) {
    if let Some(dir) = &job.job_dir {
        let listing = list_present_files(Path::new(dir));
        job.present_files = listing.files;
        job.present_other = listing.other;
    }
}

/// A fresh export directory under `dest_parent`, NEVER clobbering a prior export:
/// `{group-slug}-export`, disambiguated with `stamp` (and a counter) if that name is
/// already taken.
fn fresh_export_dir(dest_parent: &Path, group_name: &str, stamp: &str) -> Result<PathBuf, AppError> {
    fresh_export_dir_named(dest_parent, &format!("{}-export", slugify(group_name)), stamp)
}

/// [`fresh_export_dir`] for a given base name (the SI export's `{slug}-si-export`): `base`, or
/// `{base}-{stamp}`, or `{base}-{stamp}-{n}` from n = 2, the first that does not exist.
pub(crate) fn fresh_export_dir_named(dest_parent: &Path, base: &str, stamp: &str) -> Result<PathBuf, AppError> {
    let mut candidate = dest_parent.join(base);
    if candidate.exists() {
        candidate = dest_parent.join(format!("{base}-{stamp}"));
        let mut n = 2;
        while candidate.exists() {
            candidate = dest_parent.join(format!("{base}-{stamp}-{n}"));
            n += 1;
        }
    }
    std::fs::create_dir_all(&candidate)?;
    Ok(candidate)
}

/// One job's copy (ADR-021 B12 amendment, item 7): each file that arrived with the byte count
/// `fs::copy` returned, and the files of a live job that did not.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct JobCopy {
    pub copied: Vec<(String, u64)>,
    pub failed: Vec<FailedFile>,
}

/// Copy one file and check that the destination holds exactly the byte count `fs::copy`
/// returned (not a fresh stat of a source that may still be growing).
fn copy_one(from: &Path, to: &Path) -> Result<u64, String> {
    let bytes = std::fs::copy(from, to).map_err(|e| e.to_string())?;
    let written = std::fs::metadata(to).map_err(|e| format!("the copy cannot be read back: {e}"))?.len();
    if written != bytes {
        return Err(format!("fs::copy reported {bytes} bytes but the copy holds {written}"));
    }
    Ok(bytes)
}

/// Copy `names` from a job's canonical dir `src_dir` into `dst_dir` (created). The one copy every
/// export uses (item 7): a file that fails **fails the export when the job is terminal** — its
/// files are its record — and otherwise (a live job still writing; a draft) moves to `failed`
/// with its error. A missing source directory is the same failure, named `.`. An unknown status
/// counts as terminal (loud, never best-effort by default).
pub(crate) fn copy_job_files(job_id: &str, status: &str, src_dir: &Path, dst_dir: &Path, names: &[String]) -> Result<JobCopy, AppError> {
    let terminal = JobStatus::from_db(status).map_or(true, |s| s.is_terminal());
    let mut copy = JobCopy::default();
    let fail = |name: &str, error: String, copy: &mut JobCopy| {
        if terminal {
            Err(AppError::Internal(format!("export: copying {name} of job {job_id} ({status}) failed: {error}")))
        } else {
            copy.failed.push(FailedFile { name: name.to_string(), error });
            Ok(())
        }
    };
    std::fs::create_dir_all(dst_dir)?;
    if !src_dir.is_dir() {
        fail(".", format!("the job directory {} is missing", src_dir.display()), &mut copy)?;
        return Ok(copy);
    }
    for name in names {
        match copy_one(&src_dir.join(name), &dst_dir.join(name)) {
            Ok(bytes) => copy.copied.push((name.clone(), bytes)),
            Err(error) => fail(name, error, &mut copy)?,
        }
    }
    Ok(copy)
}

/// Copy each manifest job's included files from its canonical `<UUID>/` dir into
/// `export_root/<exported_dir>`, then make the manifest say what happened (item 7): `included`
/// becomes exactly the files that arrived, and a live job's failures move to `failed`. A job with
/// no `job_dir` (draft/never-run) is recorded in the manifest only — no directory, no empty-dir
/// clobber. Returns each copied job's outcome by uuid, for the post-condition. Shared by the
/// group, single-job and selection exports; the manifest is written after this.
fn copy_manifest_job_dirs(
    export_root: &Path,
    manifest: &mut ManifestV1,
    job_dir_by_id: &HashMap<&str, Option<&String>>,
) -> Result<HashMap<String, JobCopy>, AppError> {
    let mut copies = HashMap::new();
    for mjob in &mut manifest.jobs {
        let Some(Some(src_dir)) = job_dir_by_id.get(mjob.uuid.as_str()).copied() else {
            continue; // draft / no job_dir → recorded only
        };
        let dst = export_root.join(&mjob.exported_dir);
        let copy = copy_job_files(&mjob.uuid, &mjob.status, Path::new(src_dir), &dst, &mjob.files.included)?;
        mjob.files.included = copy.copied.iter().map(|(name, _)| name.clone()).collect();
        mjob.files.failed = copy.failed.clone();
        copies.insert(mjob.uuid.clone(), copy);
    }
    Ok(copies)
}

/// Write `manifest.json` (pretty JSON) into `export_root`.
pub(crate) fn write_manifest<T: serde::Serialize>(export_root: &Path, manifest: &T) -> Result<(), AppError> {
    let json = serde_json::to_string_pretty(manifest).map_err(|e| AppError::Internal(format!("serializing manifest: {e}")))?;
    let mut f = std::fs::File::create(export_root.join("manifest.json"))?;
    f.write_all(json.as_bytes())?;
    Ok(())
}

/// Item 10, every export: each file `copy` says arrived exists under `dir` with the byte count
/// the copy returned, and the manifest's `included` names exactly those files.
pub(crate) fn check_copied_files(dir: &Path, included: &[String], copy: &JobCopy) -> Result<(), String> {
    let copied: Vec<&str> = copy.copied.iter().map(|(name, _)| name.as_str()).collect();
    if included.iter().map(String::as_str).collect::<Vec<_>>() != copied {
        return Err(format!("{}: the manifest's included files {included:?} are not the copied ones {copied:?}", dir.display()));
    }
    for (name, bytes) in &copy.copied {
        let found = std::fs::metadata(dir.join(name)).map(|m| m.len());
        if found.as_ref().ok() != Some(bytes) {
            return Err(format!("{}: {name} should hold {bytes} bytes, found {found:?}", dir.display()));
        }
    }
    Ok(())
}

/// Re-read the written `manifest.json` and assert it in OUR terms (rule #9): every
/// collected job appears exactly once, every `exported_dir` is unique, every copied
/// job's dir exists on disk with each included file at the byte count the copy returned
/// (B12 amendment, item 10), and every uuid resolves to a real `jobs` row. Any mismatch
/// fails loudly rather than leaving a plausible-but-wrong export.
fn verify_export_postcondition(
    conn: &Connection,
    export_root: &Path,
    collected_job_ids: &HashSet<String>,
    copies: &HashMap<String, JobCopy>,
) -> Result<(), AppError> {
    let text = std::fs::read_to_string(export_root.join("manifest.json"))?;
    let manifest: ManifestV1 = serde_json::from_str(&text)
        .map_err(|e| AppError::Internal(format!("export post-condition: manifest unreadable: {e}")))?;

    let uuids: Vec<&str> = manifest.jobs.iter().map(|j| j.uuid.as_str()).collect();
    let uuid_set: HashSet<&str> = uuids.iter().copied().collect();
    if uuid_set.len() != uuids.len() {
        return Err(AppError::Internal(
            "export post-condition: a job appears more than once in the manifest".into(),
        ));
    }
    let collected: HashSet<&str> = collected_job_ids.iter().map(String::as_str).collect();
    if uuid_set != collected {
        return Err(AppError::Internal(
            "export post-condition: manifest jobs do not match the collected group jobs".into(),
        ));
    }

    let dirs: Vec<&str> = manifest.jobs.iter().map(|j| j.exported_dir.as_str()).collect();
    if dirs.iter().collect::<HashSet<_>>().len() != dirs.len() {
        return Err(AppError::Internal(
            "export post-condition: two jobs share an exported_dir (collision)".into(),
        ));
    }

    for job in &manifest.jobs {
        if let Some(copy) = copies.get(job.uuid.as_str()) {
            let dir = export_root.join(&job.exported_dir);
            if !dir.is_dir() {
                return Err(AppError::Internal(format!(
                    "export post-condition: exported dir {:?} missing on disk",
                    job.exported_dir
                )));
            }
            check_copied_files(&dir, &job.files.included, copy)
                .map_err(|e| AppError::Internal(format!("export post-condition: {e}")))?;
        }
        let real: bool = conn
            .query_row("SELECT 1 FROM jobs WHERE id = ?1", params![job.uuid], |_| Ok(()))
            .optional()?
            .is_some();
        if !real {
            return Err(AppError::Internal(format!(
                "export post-condition: manifest uuid {} resolves to no job row",
                job.uuid
            )));
        }
    }
    Ok(())
}

/// The testable core of `export_group` (takes `&Connection` + resolved paths + injected
/// timestamps, so it is unit-testable without a running app or a real clock).
#[allow(clippy::too_many_arguments)]
fn export_group_conn(
    conn: &Connection,
    group_id: &str,
    dest_parent: &Path,
    copy_mode: CopyMode,
    jobs_root: &Path,
    exported_at: String,
    dir_stamp: &str,
) -> Result<PathBuf, AppError> {
    // INVERTED path guard (rule #3): the delete path uses `path_is_within` to CONFIRM a
    // path is inside the managed jobs root before removing it; here we REFUSE to export
    // INTO that root, so an export can never litter or overwrite a canonical job dir.
    if path_is_within(jobs_root, dest_parent) {
        return Err(AppError::Internal(
            "refusing to export into the managed jobs directory — canonical job artifacts \
             live there (rule #3); choose another location"
                .into(),
        ));
    }

    let tree = group_subtree(conn, group_id)?; // root existence checked here (NotFound)
    let group_meta = {
        let root = &tree[0];
        GroupMeta { id: root.id.clone(), name: root.name.clone() }
    };
    let group_ids: HashSet<String> = tree.iter().map(|n| n.id.clone()).collect();

    let jobs = jobs_in_groups(conn, &group_ids)?;
    let job_ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
    let results = results_for_jobs(conn, &job_ids)?;

    let mut manifest = build_manifest(&group_meta, &jobs, &results, &tree, copy_mode, exported_at);

    // Fresh, never-clobber export root.
    let export_root = fresh_export_dir(dest_parent, &group_meta.name, dir_stamp)?;

    // Copy per job (shared with single-job export). A draft/never-run job (job_dir NULL) is
    // in the manifest but copies nothing and gets NO directory (no empty-dir clobber).
    let job_dir_by_id: HashMap<&str, Option<&String>> =
        jobs.iter().map(|j| (j.id.as_str(), j.job_dir.as_ref())).collect();
    let copies = copy_manifest_job_dirs(&export_root, &mut manifest, &job_dir_by_id)?;

    // Write the manifest — after the copy, so it records what arrived — then verify it in our terms.
    write_manifest(&export_root, &manifest)?;

    let collected: HashSet<String> = job_ids.into_iter().collect();
    verify_export_postcondition(conn, &export_root, &collected, &copies)?;

    Ok(export_root)
}

/// Export a job group (and all its sub-groups) to `dest_parent` as an ordered, readable,
/// UUID-traceable tree + `manifest.json` (ADR-021). Returns the created export directory.
/// The canonical `<UUID>/` dirs and SQLite rows are untouched — this is a projection.
#[tauri::command]
pub fn export_group(
    db: State<'_, DbState>,
    group_id: String,
    dest_parent: String,
    copy_mode: CopyMode,
) -> Result<String, AppError> {
    let conn = db.lock()?;
    // The managed jobs root — mirror of `local_backend`'s `data_dir/jobs` (rule #3 guard).
    let jobs_root = dirs::data_dir()
        .map(|d| d.join("orcastudio").join("jobs"))
        .unwrap_or_else(|| PathBuf::from("/nonexistent-jobs-root"));
    // Timestamps from SQLite so they match the app's `created_at` format, no new dep.
    let exported_at: String = conn.query_row("SELECT datetime('now')", [], |r| r.get(0))?;
    let dir_stamp: String =
        conn.query_row("SELECT strftime('%Y%m%dT%H%M%S', 'now')", [], |r| r.get(0))?;
    let path = export_group_conn(
        &conn,
        &group_id,
        Path::new(&dest_parent),
        copy_mode,
        &jobs_root,
        exported_at,
        &dir_stamp,
    )?;
    Ok(path.to_string_lossy().into_owned())
}

// ===========================================================================
// Single-job export (ADR-021 sibling) — the SAME projection for one open job, into a
// directory NAMED AFTER THE JOB (slug of its title). Reuses the group-export machinery
// (the inverted rule-#3 guard, fresh_export_dir, the copy loop, the manifest, the
// post-condition); no group resolution beyond naming the job's own group in `source`.
// ===========================================================================

/// The single job's row (+ its dir listing), or [`AppError::NotFound`] if the id is unknown.
fn single_job_row(conn: &Connection, job_id: &str) -> Result<JobRow, AppError> {
    let sql = format!("SELECT {JOB_EXPORT_COLUMNS} FROM jobs WHERE id = ?1");
    let mut job = conn
        .query_row(&sql, params![job_id], |r| {
            Ok(JobRow {
                id: r.get(0)?,
                title: r.get(1)?,
                job_type: None, // no `job_type` column — honest null (ADR-021)
                status: r.get(2)?,
                created_at: r.get(3)?,
                job_dir: r.get(4)?,
                group_id: r.get(5)?,
                pathway_id: r.get(6)?,
                source_ensemble_job_id: r.get(7)?,
                source_conformer_index: r.get(8)?,
                present_files: Vec::new(),
                present_other: Vec::new(),
            })
        })
        .optional()?
        .ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;
    fill_listing(&mut job);
    Ok(job)
}

/// The job's group as a `GroupMeta` (id + name), or `None` when the job is ungrouped OR its
/// `group_id` dangles — honest absence, never a fabricated group (the manifest carries null).
fn group_meta_of(conn: &Connection, group_id: &str) -> Result<Option<GroupMeta>, AppError> {
    let meta = conn
        .query_row(
            "SELECT id, name FROM groups WHERE id = ?1",
            params![group_id],
            |r| Ok(GroupMeta { id: r.get(0)?, name: r.get(1)? }),
        )
        .optional()?;
    Ok(meta)
}

/// The testable core of `export_job` (takes `&Connection` + resolved paths + injected
/// timestamps). Mirrors [`export_group_conn`] MINUS the group tree: one job row, its result,
/// its own group named in `source` (null if ungrouped).
#[allow(clippy::too_many_arguments)]
fn export_job_conn(
    conn: &Connection,
    job_id: &str,
    dest_parent: &Path,
    copy_mode: CopyMode,
    jobs_root: &Path,
    exported_at: String,
    dir_stamp: &str,
) -> Result<PathBuf, AppError> {
    // Same inverted rule-#3 guard as the group export: refuse to export INTO the managed
    // jobs root, so an export can never litter or overwrite a canonical job dir.
    if path_is_within(jobs_root, dest_parent) {
        return Err(AppError::Internal(
            "refusing to export into the managed jobs directory — canonical job artifacts \
             live there (rule #3); choose another location"
                .into(),
        ));
    }

    let job = single_job_row(conn, job_id)?; // NotFound if the id is unknown
    let results = results_for_jobs(conn, &[job.id.clone()])?;
    let group = match &job.group_id {
        Some(gid) => group_meta_of(conn, gid)?,
        None => None,
    };

    let mut manifest =
        build_single_job_manifest(&job, results.first(), group.as_ref(), copy_mode, exported_at);

    // Fresh, never-clobber export root: `{slug(title)}-export`.
    let export_root = fresh_export_dir(dest_parent, &job.title, dir_stamp)?;

    let job_dir_by_id: HashMap<&str, Option<&String>> =
        std::iter::once((job.id.as_str(), job.job_dir.as_ref())).collect();
    let copies = copy_manifest_job_dirs(&export_root, &mut manifest, &job_dir_by_id)?;

    write_manifest(&export_root, &manifest)?;

    let collected: HashSet<String> = HashSet::from([job.id.clone()]);
    verify_export_postcondition(conn, &export_root, &collected, &copies)?;

    Ok(export_root)
}

/// Export a SINGLE open job's folder to `dest_parent` as a readable, UUID-traceable directory
/// named after the job (slug of its title) + `manifest.json` (ADR-021 sibling of group export).
/// Returns the created export directory. The canonical `<UUID>/` dir and SQLite rows are
/// untouched — this is a projection.
#[tauri::command]
pub fn export_job(
    db: State<'_, DbState>,
    job_id: String,
    dest_parent: String,
    copy_mode: CopyMode,
) -> Result<String, AppError> {
    let conn = db.lock()?;
    let jobs_root = dirs::data_dir()
        .map(|d| d.join("orcastudio").join("jobs"))
        .unwrap_or_else(|| PathBuf::from("/nonexistent-jobs-root"));
    let exported_at: String = conn.query_row("SELECT datetime('now')", [], |r| r.get(0))?;
    let dir_stamp: String =
        conn.query_row("SELECT strftime('%Y%m%dT%H%M%S', 'now')", [], |r| r.get(0))?;
    let path = export_job_conn(
        &conn,
        &job_id,
        Path::new(&dest_parent),
        copy_mode,
        &jobs_root,
        exported_at,
        &dir_stamp,
    )?;
    Ok(path.to_string_lossy().into_owned())
}

// ===========================================================================
// Multi-job selection export (ADR-021 third projection) — the SAME projection for an
// EXPLICIT, possibly cross-group set of hand-picked jobs, into `selected-jobs-export/`.
// Reuses the group-export machinery (the inverted rule-#3 guard, fresh_export_dir, the copy
// loop, the manifest post-condition). Two identity-critical differences (both in
// `build_selection_manifest`): `source.group` is null (a selection is NOT a group), and each
// job's `group_path` is resolved against ALL groups so a cross-group job keeps its provenance.
// ===========================================================================

/// Every group in the DB as `GroupNode`s — the WHOLE tree, so a selection's `group_path`
/// resolves for a job in ANY group (not a subtree). Field order matches `group_subtree`'s rows
/// and `group_path_for`'s expected `GroupNode { id, name, parent_id }`.
fn all_group_nodes(conn: &Connection) -> Result<Vec<GroupNode>, AppError> {
    let mut stmt = conn.prepare("SELECT id, name, parent_id FROM groups")?;
    let nodes = stmt
        .query_map([], |r| {
            Ok(GroupNode { id: r.get(0)?, name: r.get(1)?, parent_id: r.get(2)? })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(nodes)
}

/// The `JobRow`s for an explicit list of job ids (+ each dir listing). The ids are **deduped
/// before the query** so a repeated id projects ONCE (the post-condition's "appears exactly
/// once" is the second line, not the first). If any distinct requested id resolves to no row,
/// this fails loudly with [`AppError::NotFound`] naming the missing id(s) — a partial export is
/// never written.
fn fetch_jobs_by_ids(conn: &Connection, job_ids: &[String]) -> Result<Vec<JobRow>, AppError> {
    // Dedup on ingest, preserving first-seen order (only used for the "missing" report).
    let mut seen: HashSet<&str> = HashSet::new();
    let mut wanted: Vec<&str> = Vec::new();
    for id in job_ids {
        if seen.insert(id.as_str()) {
            wanted.push(id.as_str());
        }
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }

    let placeholders = wanted.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!("SELECT {JOB_EXPORT_COLUMNS} FROM jobs WHERE id IN ({placeholders})");
    let mut stmt = conn.prepare(&sql)?;
    let mut jobs = stmt
        .query_map(params_from_iter(wanted.iter()), |r| {
            Ok(JobRow {
                id: r.get(0)?,
                title: r.get(1)?,
                job_type: None, // no `job_type` column — honest null (ADR-021)
                status: r.get(2)?,
                created_at: r.get(3)?,
                job_dir: r.get(4)?,
                group_id: r.get(5)?,
                pathway_id: r.get(6)?,
                source_ensemble_job_id: r.get(7)?,
                source_conformer_index: r.get(8)?,
                present_files: Vec::new(),
                present_other: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    // Fail loudly on any unknown id — name every one that resolved to no row.
    let returned: HashSet<&str> = jobs.iter().map(|j| j.id.as_str()).collect();
    let missing: Vec<&str> = wanted.iter().copied().filter(|id| !returned.contains(id)).collect();
    if !missing.is_empty() {
        return Err(AppError::NotFound(format!(
            "selection export: job id(s) not found: {}",
            missing.join(", ")
        )));
    }

    for job in &mut jobs {
        fill_listing(job);
    }
    Ok(jobs)
}

/// The testable core of `export_selection` (takes `&Connection` + resolved paths + injected
/// timestamps). Mirrors [`export_group_conn`] but over an EXPLICIT id list: no group tree walk,
/// `source.group` is null, and `group_path` resolves against ALL groups.
#[allow(clippy::too_many_arguments)]
fn export_selection_conn(
    conn: &Connection,
    job_ids: &[String],
    dest_parent: &Path,
    copy_mode: CopyMode,
    jobs_root: &Path,
    exported_at: String,
    dir_stamp: &str,
) -> Result<PathBuf, AppError> {
    // Same inverted rule-#3 guard as the other two projections: refuse to export INTO the
    // managed jobs root, so an export can never litter or overwrite a canonical job dir.
    if path_is_within(jobs_root, dest_parent) {
        return Err(AppError::Internal(
            "refusing to export into the managed jobs directory — canonical job artifacts \
             live there (rule #3); choose another location"
                .into(),
        ));
    }

    // An empty selection is a caller error, not an empty export — reject BEFORE any write.
    if job_ids.is_empty() {
        return Err(AppError::Internal(
            "selection export: no jobs selected — nothing to export".into(),
        ));
    }

    let jobs = fetch_jobs_by_ids(conn, job_ids)?; // dedups; NotFound on any unknown id
    let collected_ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
    let results = results_for_jobs(conn, &collected_ids)?;
    let all_groups = all_group_nodes(conn)?;

    let mut manifest =
        build_selection_manifest(&jobs, &results, &all_groups, copy_mode, exported_at);

    // Fresh, never-clobber export root: `selected-jobs-export/`.
    let export_root = fresh_export_dir(dest_parent, "selected jobs", dir_stamp)?;

    let job_dir_by_id: HashMap<&str, Option<&String>> =
        jobs.iter().map(|j| (j.id.as_str(), j.job_dir.as_ref())).collect();
    let copies = copy_manifest_job_dirs(&export_root, &mut manifest, &job_dir_by_id)?;

    write_manifest(&export_root, &manifest)?;

    let collected: HashSet<String> = collected_ids.into_iter().collect();
    verify_export_postcondition(conn, &export_root, &collected, &copies)?;

    Ok(export_root)
}

/// Export an EXPLICIT, possibly cross-group selection of jobs to `dest_parent` as a readable,
/// UUID-traceable `selected-jobs-export/` tree + `manifest.json` (ADR-021 third projection).
/// Returns the created export directory. The canonical `<UUID>/` dirs and SQLite rows are
/// untouched — this is a projection. `source.group` is null (a selection is not a group); each
/// job's real provenance is preserved in its own `group_path`.
#[tauri::command]
pub fn export_selection(
    db: State<'_, DbState>,
    job_ids: Vec<String>,
    dest_parent: String,
    copy_mode: CopyMode,
) -> Result<String, AppError> {
    let conn = db.lock()?;
    let jobs_root = dirs::data_dir()
        .map(|d| d.join("orcastudio").join("jobs"))
        .unwrap_or_else(|| PathBuf::from("/nonexistent-jobs-root"));
    let exported_at: String = conn.query_row("SELECT datetime('now')", [], |r| r.get(0))?;
    let dir_stamp: String =
        conn.query_row("SELECT strftime('%Y%m%dT%H%M%S', 'now')", [], |r| r.get(0))?;
    let path = export_selection_conn(
        &conn,
        &job_ids,
        Path::new(&dest_parent),
        copy_mode,
        &jobs_root,
        exported_at,
        &dir_stamp,
    )?;
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_inside_the_data_dir_is_refused() {
        if let Some(dir) = dirs::data_dir() {
            let inside = dir.join("orcastudio").join("jobs").join("x").join("export.xyz");
            assert!(reject_if_in_data_dir(&inside).is_err());
        }
    }

    #[test]
    fn a_path_outside_is_allowed() {
        let outside = std::env::temp_dir().join("orcastudio_export_test.xyz");
        assert!(reject_if_in_data_dir(&outside).is_ok());
    }

    // --- Group export (Part B) ------------------------------------------------

    use crate::db::init_db;
    use rusqlite::params;

    /// A migrated DB + a unique scratch root per test (process id + atomic counter),
    /// so parallel test runs never collide.
    fn scratch(tag: &str) -> (Connection, PathBuf) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "orcastudio-export-{}-{}-{}",
            tag,
            std::process::id(),
            n
        ));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        let conn = init_db(&root.join("db")).expect("init_db");
        (conn, root)
    }

    fn mk_group(conn: &Connection, id: &str, name: &str, parent: Option<&str>) {
        conn.execute(
            "INSERT INTO groups (id, name, parent_id) VALUES (?1, ?2, ?3)",
            params![id, name, parent],
        )
        .unwrap();
    }

    /// Insert a job with a real on-disk `job_dir` under `jobs_root/<id>` containing the
    /// given files, and return that dir. `created_at` is set explicitly for ordering.
    fn mk_job_with_dir(
        conn: &Connection,
        jobs_root: &Path,
        id: &str,
        title: &str,
        group: &str,
        created_at: &str,
        files: &[&str],
    ) -> PathBuf {
        let dir = jobs_root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), format!("contents-of-{f}")).unwrap();
        }
        conn.execute(
            "INSERT INTO jobs (id, title, input_content, status, job_dir, group_id, created_at) \
             VALUES (?1, ?2, ?3, 'parsed', ?4, ?5, ?6)",
            params![id, title, "! Opt", dir.to_string_lossy(), group, created_at],
        )
        .unwrap();
        dir
    }

    /// Snapshot every file under `dir` as (relative-name → bytes) for a byte-equality check.
    fn snapshot(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut m = std::collections::BTreeMap::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.file_type().unwrap().is_file() {
                m.insert(
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).unwrap(),
                );
            }
        }
        m
    }

    /// m1: the headline path. A group with sub-groups exports to readable, ordered dirs
    /// and a manifest that round-trips uuid ↔ name ↔ structure. m4: curated mode leaves
    /// `.gbw` off disk but records it in `manifest.omitted`.
    #[test]
    fn export_projects_group_to_ordered_dirs_and_manifest() {
        let (conn, root) = scratch("m1");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        mk_group(&conn, "g-root", "HCN reduction", None);
        mk_group(&conn, "g-sub", "si-face", Some("g-root"));
        let d1 = mk_job_with_dir(
            &conn, &jobs_root, "j1", "HCN opt", "g-root", "2026-08-14T10:00:00",
            &["input.inp", "input.property.txt", "input.gbw"],
        );
        mk_job_with_dir(
            &conn, &jobs_root, "j2", "HNC opt", "g-sub", "2026-08-14T11:00:00",
            &["input.inp", "input.property.txt"],
        );
        // A parsed-results row for j1.
        conn.execute(
            "INSERT INTO results (job_id, final_energy_eh, imaginary_count, data_json, parser_version) \
             VALUES ('j1', -93.42, 0, '{}', 1)",
            [],
        )
        .unwrap();

        let before = snapshot(&d1);

        let out = export_group_conn(
            &conn, "g-root", &dest, CopyMode::Curated, &jobs_root,
            "2026-08-14 12:00:00".into(), "20260814T120000",
        )
        .expect("export should succeed");

        // Manifest round-trips.
        let text = std::fs::read_to_string(out.join("manifest.json")).unwrap();
        let m: ManifestV1 = serde_json::from_str(&text).unwrap();
        assert_eq!(m.jobs.len(), 2);
        assert_eq!(m.source.group_name.as_deref(), Some("HCN reduction"));
        // Creation order: j1 first (01_), j2 second (02_).
        assert_eq!(m.jobs[0].uuid, "j1");
        assert_eq!(m.jobs[0].exported_dir, "1_hcn-opt");
        assert_eq!(m.jobs[1].uuid, "j2");
        assert_eq!(m.jobs[1].exported_dir, "2_hnc-opt");
        // group_path reflects the tree.
        assert_eq!(m.jobs[0].group_path, vec!["HCN reduction"]);
        assert_eq!(m.jobs[1].group_path, vec!["HCN reduction", "si-face"]);
        // j1 result carried, j2 has none (null, not zero).
        assert_eq!(m.jobs[0].results.as_ref().unwrap().energy_eh, Some(-93.42));
        assert!(m.jobs[1].results.is_none());

        // m4: curated — .gbw recorded as omitted, absent on disk; property.txt copied.
        assert!(m.jobs[0].files.omitted.contains(&"input.gbw".to_string()));
        assert!(m.jobs[0].files.included.contains(&"input.property.txt".to_string()));
        assert!(out.join("1_hcn-opt").join("input.property.txt").exists());
        assert!(!out.join("1_hcn-opt").join("input.gbw").exists());

        // m3: the canonical source dir is byte-for-byte unchanged (projection only).
        assert_eq!(before, snapshot(&d1), "canonical job dir must be untouched");

        std::fs::remove_dir_all(&root).ok();
    }

    /// m2 (negative): two jobs both titled "Opt" get distinct dirs — neither overwrites
    /// the other, and both are copied.
    #[test]
    fn two_same_titled_jobs_do_not_clobber() {
        let (conn, root) = scratch("m2");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        mk_group(&conn, "g", "study", None);
        mk_job_with_dir(&conn, &jobs_root, "j1", "Opt", "g", "2026-08-14T10:00:00", &["input.inp"]);
        mk_job_with_dir(&conn, &jobs_root, "j2", "Opt", "g", "2026-08-14T11:00:00", &["input.inp"]);

        let out = export_group_conn(
            &conn, "g", &dest, CopyMode::Full, &jobs_root,
            "2026-08-14 12:00:00".into(), "stamp",
        )
        .unwrap();

        assert!(out.join("1_opt").join("input.inp").exists());
        assert!(out.join("2_opt").join("input.inp").exists());
    }

    /// Inverted path guard: exporting INTO the managed jobs root is refused (rule #3).
    #[test]
    fn export_into_jobs_root_is_refused() {
        let (conn, root) = scratch("guard");
        let jobs_root = root.join("jobs");
        std::fs::create_dir_all(&jobs_root).unwrap();
        mk_group(&conn, "g", "study", None);

        // dest inside jobs_root → refused.
        let inside = jobs_root.join("sneaky");
        std::fs::create_dir_all(&inside).unwrap();
        let err = export_group_conn(
            &conn, "g", &inside, CopyMode::Curated, &jobs_root, "t".into(), "s",
        );
        assert!(matches!(err, Err(AppError::Internal(_))), "must refuse export into jobs root");
    }

    /// A draft/never-run job (job_dir NULL) is recorded in the manifest with empty files
    /// and gets NO directory — no empty-dir clobber. The post-condition still passes.
    #[test]
    fn draft_job_is_recorded_but_not_copied() {
        let (conn, root) = scratch("draft");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        mk_group(&conn, "g", "study", None);
        // A draft: no job_dir.
        conn.execute(
            "INSERT INTO jobs (id, title, input_content, status, group_id, created_at) \
             VALUES ('draft1', 'Untitled', '! Opt', 'draft', 'g', '2026-08-14T09:00:00')",
            [],
        )
        .unwrap();
        mk_job_with_dir(&conn, &jobs_root, "j1", "Opt", "g", "2026-08-14T10:00:00", &["input.inp"]);

        let out = export_group_conn(
            &conn, "g", &dest, CopyMode::Curated, &jobs_root, "t".into(), "s",
        )
        .unwrap();

        let m: ManifestV1 =
            serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
        let draft = m.jobs.iter().find(|j| j.uuid == "draft1").unwrap();
        assert!(draft.files.included.is_empty() && draft.files.omitted.is_empty());
        assert!(!out.join(&draft.exported_dir).exists(), "draft must get no directory");
        // The real job WAS copied.
        let real = m.jobs.iter().find(|j| j.uuid == "j1").unwrap();
        assert!(out.join(&real.exported_dir).join("input.inp").exists());

        std::fs::remove_dir_all(&root).ok();
    }

    /// A fresh export never clobbers a prior one: a second export lands in a distinct dir.
    #[test]
    fn second_export_does_not_clobber_first() {
        let (conn, root) = scratch("fresh");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        mk_group(&conn, "g", "study", None);
        mk_job_with_dir(&conn, &jobs_root, "j1", "Opt", "g", "2026-08-14T10:00:00", &["input.inp"]);

        let a = export_group_conn(
            &conn, "g", &dest, CopyMode::Curated, &jobs_root, "t".into(), "20260814T120000",
        )
        .unwrap();
        let b = export_group_conn(
            &conn, "g", &dest, CopyMode::Curated, &jobs_root, "t".into(), "20260814T120000",
        )
        .unwrap();
        assert_ne!(a, b, "second export must not reuse the first dir");
        assert!(a.exists() && b.exists());

        std::fs::remove_dir_all(&root).ok();
    }

    /// A missing group is NotFound (nothing is written).
    #[test]
    fn export_missing_group_is_not_found() {
        let (conn, root) = scratch("nf");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = export_group_conn(
            &conn, "no-such", &dest, CopyMode::Curated, &root.join("jobs"), "t".into(), "s",
        );
        assert!(matches!(err, Err(AppError::NotFound(_))));
        std::fs::remove_dir_all(&root).ok();
    }

    // --- Copy outcomes and the post-condition (ADR-021 B12 amendment, items 7 and 10) -----

    /// Item 7: a file a live job cannot give moves to `failed` with its error; the same failure fails
    /// the export for a terminal job; a missing source directory likewise (named `.`). NEGATIVE
    /// CONTROLS: treat every job as terminal → red at `[ctl:live_failed]`; treat none as terminal →
    /// red at `[ctl:terminal_fatal]`.
    #[test]
    fn a_failed_copy_is_recorded_for_a_live_job_and_fatal_for_a_terminal_one() {
        let (_conn, root) = scratch("copy-outcome");
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("input.inp"), "! Opt\n").unwrap();
        let names = vec!["input.inp".to_string(), "ghost.out".to_string()];

        let live = copy_job_files("j", "running", &src, &root.join("live"), &names);
        let live = live.unwrap_or_else(|e| panic!("[ctl:live_failed] a live job's failure is not fatal: {e:?}"));
        assert_eq!(live.copied, [("input.inp".to_string(), 6)]);
        assert_eq!(live.failed.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["ghost.out"], "[ctl:live_failed]");

        let terminal = copy_job_files("j", "parsed", &src, &root.join("terminal"), &names);
        assert!(matches!(&terminal, Err(AppError::Internal(m)) if m.contains("ghost.out")), "[ctl:terminal_fatal] {terminal:?}");

        let gone = root.join("no-such-dir");
        assert!(copy_job_files("j", "completed", &gone, &root.join("t2"), &names).is_err(), "[ctl:terminal_fatal] a missing dir");
        let queued = copy_job_files("j", "queued", &gone, &root.join("t3"), &names).unwrap();
        assert_eq!(queued.failed.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["."]);
        std::fs::remove_dir_all(&root).ok();
    }

    /// Item 7: the manifest is built from the copy's outcome — a live job's vanished file leaves
    /// `included` and is listed in `failed`. NEGATIVE CONTROL: keep the planned `included` → red at
    /// `[ctl:manifest_from_copy]`.
    #[test]
    fn the_manifest_records_what_the_copy_did() {
        let (conn, root) = scratch("from-copy");
        let jobs_root = root.join("jobs");
        mk_group(&conn, "g", "study", None);
        mk_job_with_dir(&conn, &jobs_root, "j1", "Opt", "g", "2026-08-14T10:00:00", &["input.inp"]);
        conn.execute("UPDATE jobs SET status = 'running' WHERE id = 'j1'", []).unwrap();
        let mut jobs = jobs_in_groups(&conn, &HashSet::from(["g".to_string()])).unwrap();
        jobs[0].present_files.push("output.out".into()); // listed, then gone before the copy
        let mut manifest = build_manifest(&GroupMeta { id: "g".into(), name: "study".into() }, &jobs, &[], &[], CopyMode::Curated, "t".into());
        let out = fresh_export_dir(&root, "study", "s").unwrap();
        let by_id: HashMap<&str, Option<&String>> = jobs.iter().map(|j| (j.id.as_str(), j.job_dir.as_ref())).collect();
        let copies = copy_manifest_job_dirs(&out, &mut manifest, &by_id).unwrap();
        let files = &manifest.jobs[0].files;
        assert_eq!(files.included, ["input.inp"], "[ctl:manifest_from_copy]");
        assert_eq!(files.failed.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["output.out"]);
        write_manifest(&out, &manifest).unwrap();
        verify_export_postcondition(&conn, &out, &HashSet::from(["j1".to_string()]), &copies).unwrap();
        std::fs::remove_dir_all(&root).ok();
    }

    /// Item 7: a job dir's subdirectory is recorded in `files.omitted` as `name/` in both modes,
    /// never dropped silently. NEGATIVE CONTROL: skip directories in the listing → red at
    /// `[ctl:subdir_omitted]`.
    #[test]
    fn a_subdirectory_is_recorded_as_omitted_in_both_modes() {
        for mode in [CopyMode::Curated, CopyMode::Full] {
            let (conn, root) = scratch("subdir");
            let jobs_root = root.join("jobs");
            let dest = root.join("dest");
            std::fs::create_dir_all(&dest).unwrap();
            mk_group(&conn, "g", "study", None);
            let dir = mk_job_with_dir(&conn, &jobs_root, "j1", "Opt", "g", "2026-08-14T10:00:00", &["input.inp"]);
            std::fs::create_dir_all(dir.join("scratch")).unwrap();
            let out = export_group_conn(&conn, "g", &dest, mode.clone(), &jobs_root, "t".into(), "s").unwrap();
            let m: ManifestV1 = serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
            assert!(m.jobs[0].files.omitted.contains(&"scratch/".to_string()), "[ctl:subdir_omitted] {mode:?}: {:?}", m.jobs[0].files);
            assert!(!out.join(&m.jobs[0].exported_dir).join("scratch").exists());
            std::fs::remove_dir_all(&root).ok();
        }
    }

    /// Item 10: `verify_export_postcondition` bites — a copied job's directory removed, or a copied
    /// file whose size is not the byte count the copy returned, fails it (the tampering is the
    /// demonstrated negative control). NEGATIVE CONTROLS on the check itself: drop the directory
    /// check → red at `[ctl:postcondition_dir]`; drop the byte-count check → red at
    /// `[ctl:postcondition_bytes]`.
    #[test]
    fn the_postcondition_checks_each_copied_dir_and_byte_count() {
        let (conn, root) = scratch("postcondition");
        let jobs_root = root.join("jobs");
        mk_group(&conn, "g", "study", None);
        mk_job_with_dir(&conn, &jobs_root, "j1", "Opt", "g", "2026-08-14T10:00:00", &["input.inp", "output.out"]);
        let collected = HashSet::from(["j1".to_string()]);
        let export = |stamp: &str| {
            let jobs = jobs_in_groups(&conn, &HashSet::from(["g".to_string()])).unwrap();
            let mut manifest = build_manifest(&GroupMeta { id: "g".into(), name: "study".into() }, &jobs, &[], &[], CopyMode::Curated, "t".into());
            let out = fresh_export_dir(&root, "study", stamp).unwrap();
            let by_id: HashMap<&str, Option<&String>> = jobs.iter().map(|j| (j.id.as_str(), j.job_dir.as_ref())).collect();
            let copies = copy_manifest_job_dirs(&out, &mut manifest, &by_id).unwrap();
            write_manifest(&out, &manifest).unwrap();
            (out.join(&manifest.jobs[0].exported_dir), out, copies)
        };

        let (dir, out, copies) = export("a");
        verify_export_postcondition(&conn, &out, &collected, &copies).unwrap();
        std::fs::write(dir.join("output.out"), "short").unwrap();
        let truncated = verify_export_postcondition(&conn, &out, &collected, &copies);
        assert!(matches!(&truncated, Err(AppError::Internal(m)) if m.contains("output.out should hold")), "[ctl:postcondition_bytes] {truncated:?}");

        let (dir, out, copies) = export("b");
        std::fs::remove_dir_all(&dir).unwrap();
        let removed = verify_export_postcondition(&conn, &out, &collected, &copies);
        assert!(matches!(&removed, Err(AppError::Internal(m)) if m.contains("missing on disk")), "[ctl:postcondition_dir] {removed:?}");
        std::fs::remove_dir_all(&root).ok();
    }

    // --- Single-job export (Part B) -------------------------------------------

    /// Insert an UNGROUPED job with a real on-disk `job_dir` (group_id NULL) — the group
    /// helper always sets a group, so single-job tests need this variant.
    fn mk_ungrouped_job_with_dir(
        conn: &Connection,
        jobs_root: &Path,
        id: &str,
        title: &str,
        files: &[&str],
    ) -> PathBuf {
        let dir = jobs_root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), format!("contents-of-{f}")).unwrap();
        }
        conn.execute(
            "INSERT INTO jobs (id, title, input_content, status, job_dir, created_at) \
             VALUES (?1, ?2, ?3, 'parsed', ?4, '2026-08-14T10:00:00')",
            params![id, title, "! Opt", dir.to_string_lossy()],
        )
        .unwrap();
        dir
    }

    /// m1 + m3: a GROUPED single job exports to `{slug(title)}-export/{slug(title)}/…` + a
    /// manifest that round-trips uuid↔name and names the job's group; curated leaves `.gbw`
    /// off disk but records it in `omitted`; the canonical `<UUID>/` dir is byte-unchanged.
    #[test]
    fn export_job_projects_single_job_and_manifest() {
        let (conn, root) = scratch("sj-m1");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        mk_group(&conn, "g", "HCN reduction", None);
        let d1 = mk_job_with_dir(
            &conn, &jobs_root, "j1", "HCN Opt Freq", "g", "2026-08-14T10:00:00",
            &["input.inp", "input.property.txt", "input.gbw"],
        );
        conn.execute(
            "INSERT INTO results (job_id, final_energy_eh, imaginary_count, data_json, parser_version) \
             VALUES ('j1', -93.42, 0, '{}', 1)",
            [],
        )
        .unwrap();
        let before = snapshot(&d1);

        let out = export_job_conn(
            &conn, "j1", &dest, CopyMode::Curated, &jobs_root, "2026-08-14 12:00:00".into(), "stamp",
        )
        .expect("single-job export should succeed");

        // The export root is named after the JOB (slug of its title).
        assert_eq!(out.file_name().unwrap(), "hcn-opt-freq-export");
        let m: ManifestV1 =
            serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m.jobs.len(), 1);
        assert_eq!(m.jobs[0].uuid, "j1");
        // NO numeric prefix — the artifact dir is just the slug.
        assert_eq!(m.jobs[0].exported_dir, "hcn-opt-freq");
        assert_eq!(m.source.group_name.as_deref(), Some("HCN reduction"));
        assert_eq!(m.jobs[0].results.as_ref().unwrap().energy_eh, Some(-93.42));

        // Curated: property.txt copied, .gbw omitted-not-copied but recorded.
        assert!(out.join("hcn-opt-freq").join("input.property.txt").exists());
        assert!(!out.join("hcn-opt-freq").join("input.gbw").exists());
        assert!(m.jobs[0].files.omitted.contains(&"input.gbw".to_string()));
        // m3: canonical source dir untouched (projection only).
        assert_eq!(before, snapshot(&d1), "canonical job dir must be untouched");

        std::fs::remove_dir_all(&root).ok();
    }

    /// m4: an UNGROUPED job's manifest carries `source.group = null` — no fabricated group.
    #[test]
    fn export_job_ungrouped_source_group_is_null() {
        let (conn, root) = scratch("sj-m4");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        mk_ungrouped_job_with_dir(&conn, &jobs_root, "j1", "scratch", &["input.inp"]);

        let out = export_job_conn(
            &conn, "j1", &dest, CopyMode::Full, &jobs_root, "t".into(), "s",
        )
        .unwrap();
        let m: ManifestV1 =
            serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
        assert!(m.source.group_id.is_none(), "ungrouped → null group, not fabricated");
        assert!(m.source.group_name.is_none());
        assert!(m.jobs[0].group_path.is_empty());
        assert!(out.join("scratch").join("input.inp").exists());

        std::fs::remove_dir_all(&root).ok();
    }

    /// m2 (negative): exporting a single job INTO the managed jobs root is refused (rule #3).
    #[test]
    fn export_job_into_jobs_root_is_refused() {
        let (conn, root) = scratch("sj-guard");
        let jobs_root = root.join("jobs");
        mk_ungrouped_job_with_dir(&conn, &jobs_root, "j1", "Opt", &["input.inp"]);
        let inside = jobs_root.join("sneaky");
        std::fs::create_dir_all(&inside).unwrap();
        let err = export_job_conn(
            &conn, "j1", &inside, CopyMode::Curated, &jobs_root, "t".into(), "s",
        );
        assert!(matches!(err, Err(AppError::Internal(_))), "must refuse export into jobs root");
        std::fs::remove_dir_all(&root).ok();
    }

    /// An unknown job id is NotFound (nothing written).
    #[test]
    fn export_job_missing_is_not_found() {
        let (conn, root) = scratch("sj-nf");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = export_job_conn(
            &conn, "no-such", &dest, CopyMode::Curated, &root.join("jobs"), "t".into(), "s",
        );
        assert!(matches!(err, Err(AppError::NotFound(_))));
        std::fs::remove_dir_all(&root).ok();
    }

    /// A draft single job (job_dir NULL) exports the manifest only — no artifact dir, and the
    /// post-condition still passes (mirrors the group-export draft case).
    #[test]
    fn export_job_draft_writes_manifest_only() {
        let (conn, root) = scratch("sj-draft");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        conn.execute(
            "INSERT INTO jobs (id, title, input_content, status, created_at) \
             VALUES ('draft1', 'Untitled draft', '! Opt', 'draft', '2026-08-14T09:00:00')",
            [],
        )
        .unwrap();

        let out = export_job_conn(
            &conn, "draft1", &dest, CopyMode::Curated, &root.join("jobs"), "t".into(), "s",
        )
        .unwrap();
        let m: ManifestV1 =
            serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m.jobs.len(), 1);
        assert!(m.jobs[0].files.included.is_empty() && m.jobs[0].files.omitted.is_empty());
        assert!(!out.join(&m.jobs[0].exported_dir).exists(), "draft gets no artifact dir");

        std::fs::remove_dir_all(&root).ok();
    }

    // --- Multi-job selection export (Part B) ----------------------------------

    /// An empty selection is a caller error — Err, and NOTHING is written under dest.
    #[test]
    fn export_selection_rejects_empty() {
        let (conn, root) = scratch("sel-empty");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        let err = export_selection_conn(
            &conn, &[], &dest, CopyMode::Curated, &root.join("jobs"), "t".into(), "s",
        );
        assert!(matches!(err, Err(AppError::Internal(_))), "empty selection must be refused");
        // Nothing created under dest.
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0, "no export dir on empty selection");

        std::fs::remove_dir_all(&root).ok();
    }

    /// BITE (unknown id): a selection containing a ghost id fails loudly, NAMING the ghost, and
    /// no export dir is written. Removing the missing-id guard would let it export the real job
    /// only — a silent partial export.
    #[test]
    fn export_selection_unknown_id_fails_naming_it() {
        let (conn, root) = scratch("sel-ghost");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        mk_group(&conn, "g", "study", None);
        mk_job_with_dir(&conn, &jobs_root, "real", "Opt", "g", "2026-08-14T10:00:00", &["input.inp"]);

        let err = export_selection_conn(
            &conn,
            &["real".into(), "ghost".into()],
            &dest,
            CopyMode::Curated,
            &jobs_root,
            "t".into(),
            "s",
        );
        match err {
            Err(AppError::NotFound(msg)) => assert!(msg.contains("ghost"), "must name the missing id: {msg}"),
            other => panic!("expected NotFound naming the ghost, got {other:?}"),
        }
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0, "no export dir on unknown id");

        std::fs::remove_dir_all(&root).ok();
    }

    /// m1: two REAL jobs in two DIFFERENT groups → `selected-jobs-export/` has `1_`/`2_` dirs with
    /// the curated files + `manifest.json` where `source.group_id` is null, 2 entries, 2 distinct
    /// non-empty `group_path`s; the post-condition passes.
    #[test]
    fn export_selection_cross_group_projects_both() {
        let (conn, root) = scratch("sel-cross");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        mk_group(&conn, "g-a", "group A", None);
        mk_group(&conn, "g-b", "group B", None);
        mk_job_with_dir(
            &conn, &jobs_root, "ja", "job in A", "g-a", "2026-08-14T10:00:00",
            &["input.inp", "input.property.txt"],
        );
        mk_job_with_dir(
            &conn, &jobs_root, "jb", "job in B", "g-b", "2026-08-14T11:00:00",
            &["input.inp", "input.property.txt"],
        );

        let out = export_selection_conn(
            &conn,
            &["ja".into(), "jb".into()],
            &dest,
            CopyMode::Curated,
            &jobs_root,
            "2026-08-14 12:00:00".into(),
            "stamp",
        )
        .expect("cross-group selection export should succeed");

        assert_eq!(out.file_name().unwrap(), "selected-jobs-export");

        let m: ManifestV1 =
            serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m.jobs.len(), 2);
        // source.group is null — a selection is NOT a group (never fabricated).
        assert!(m.source.group_id.is_none(), "selection source.group_id must be null");
        assert!(m.source.group_name.is_none());
        // Two distinct, non-empty group_paths (provenance preserved against ALL groups).
        let paths: Vec<&Vec<String>> = m.jobs.iter().map(|j| &j.group_path).collect();
        assert!(paths.iter().all(|p| !p.is_empty()), "each job keeps a non-empty group_path");
        assert_ne!(paths[0], paths[1], "the two jobs' group_paths differ");
        // Ordered 1_/2_ by created_at; the curated files landed on disk.
        assert_eq!(m.jobs[0].exported_dir, "1_job-in-a");
        assert_eq!(m.jobs[1].exported_dir, "2_job-in-b");
        assert!(out.join("1_job-in-a").join("input.property.txt").exists());
        assert!(out.join("2_job-in-b").join("input.property.txt").exists());

        std::fs::remove_dir_all(&root).ok();
    }

    /// BITE (dedup): the SAME id passed twice exports ONCE — the dedup on ingest means the
    /// post-condition's "appears exactly once" never trips (it stays the second line, not the
    /// first). Without ingest dedup the manifest would carry the job twice and fail.
    #[test]
    fn export_selection_dedups_repeated_id() {
        let (conn, root) = scratch("sel-dedup");
        let jobs_root = root.join("jobs");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        mk_group(&conn, "g", "study", None);
        mk_job_with_dir(&conn, &jobs_root, "j1", "Opt", "g", "2026-08-14T10:00:00", &["input.inp"]);

        let out = export_selection_conn(
            &conn,
            &["j1".into(), "j1".into()],
            &dest,
            CopyMode::Full,
            &jobs_root,
            "t".into(),
            "s",
        )
        .expect("a duplicate id must dedup and export once");

        let m: ManifestV1 =
            serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m.jobs.len(), 1, "a repeated id is exported exactly once");
        assert!(out.join(&m.jobs[0].exported_dir).join("input.inp").exists());

        std::fs::remove_dir_all(&root).ok();
    }

    /// Inverted path guard (rule #3): a selection export INTO the managed jobs root is refused —
    /// reuses the same guard as the group/single-job projections.
    #[test]
    fn export_selection_refuses_inside_jobs_root() {
        let (conn, root) = scratch("sel-guard");
        let jobs_root = root.join("jobs");
        mk_group(&conn, "g", "study", None);
        mk_job_with_dir(&conn, &jobs_root, "j1", "Opt", "g", "2026-08-14T10:00:00", &["input.inp"]);

        let inside = jobs_root.join("sneaky");
        std::fs::create_dir_all(&inside).unwrap();
        let err = export_selection_conn(
            &conn, &["j1".into()], &inside, CopyMode::Curated, &jobs_root, "t".into(), "s",
        );
        assert!(matches!(err, Err(AppError::Internal(_))), "must refuse export into jobs root");

        std::fs::remove_dir_all(&root).ok();
    }
}
