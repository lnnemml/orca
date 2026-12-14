//! The SI export — the WIRING (ADR-021 B12 amendment, the Commands section): the database reads, the
//! copy, and the two Tauri commands `si_export_plan` and `export_group_si`. The rules and the text
//! are the pure core, `commands::si_export`; the codes are `commands::si_codes(_store)`.
//!
//! **One consistent database state, in three phases** (N-MED-3):
//! 1. [`prepare_si_export_conn`], under the `DbState` lock: read the tree, the jobs and their
//!    results, refuse what item 6 refuses (stale jobs unless `allow_stale`), assign the new codes in
//!    A1's one transaction (it re-validates the prefixes and refuses before any write), read the
//!    codes back, and derive every job's facts. This is the snapshot the files are written from.
//! 2. [`write_si_export`], **without** the lock: the copy reads only the canonical job directories
//!    and writes only under the new export root.
//! 3. [`verify_si_db_side_conn`], under the lock again: re-read the codes, the jobs' existence and
//!    their results rows and compare them with the snapshot — a job deleted or re-parsed while the
//!    copy ran fails the export loudly. The lock is **released** before [`verify_si_files`] reads
//!    every written file back (item 10): the files are checked against the snapshot, not the
//!    database, so this does not weaken N-MED-3 and IPC calls do not queue behind the read-back.
//!
//! Both path guards (the managed jobs root and the app data directory) run before anything is read.
//!
//! **Off the IPC thread, one run at a time** (ADR-021 B12 amendment, Part B additions): the commands
//! `export_group_si` and `import_si_codes` are `async` and run on `spawn_blocking` (the
//! `reparse_stale_jobs` pattern), each claiming the one shared flag [`SI_RUN_RUNNING`] first
//! ([`claim_si_run`]); a second SI export or code import while one runs is refused with
//! [`SI_RUN_REFUSAL`], not queued. A bulk re-parse is not excluded: one during the copy fails
//! N-MED-3 loudly.
//!
//! `si_check_prefix` answers the dialog's typed prefix with the export's own rule
//! (`si_codes::check_candidate`), read-only.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rusqlite::{params_from_iter, Connection};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::commands::export::{
    app_data_root, copy_job_files, fresh_export_dir_named, list_present_files, managed_jobs_root, reject_if_in_jobs_root,
    reject_if_under_app_root, write_manifest, JobCopy,
};
use crate::commands::export_group::{partition_files, slugify, CopyMode};
use crate::commands::reparse::{list_stale_jobs_conn, BulkRunGuard, StaleReason};
use crate::commands::settings::DbState;
use crate::commands::si_codes::{check_candidate, check_disjoint, plan_units, NewCode, SiCode, SiRefusal, SiUnit, UnitPlan};
use crate::commands::si_codes_store::{assign_si_codes_conn, read_stored_codes};
use crate::commands::si_export::layout::{folder_tree, FolderTree, SiGroup};
use crate::commands::si_export::manifest::{build_manifest_v2, JobFiles};
use crate::commands::si_export::plan::{check_jobs, job_facts, stale_without_geometry, JobFacts, Placement, SiJob, SiResultRow, SiSnapshot};
use crate::commands::si_export::text::{index_csv, job_info, readme, row_values, xyz_text};
use crate::commands::si_export::verify::{
    check_geometries, check_group_dirs, check_index, check_job_infos, check_manifest, compare_db_side, DbSide,
};
use crate::error::AppError;

// --- reads ---------------------------------------------------------------------------------------

/// Every group, for the folder order (the walk itself is pure and cycle-safe).
fn read_groups(conn: &Connection) -> Result<Vec<SiGroup>, AppError> {
    let mut stmt = conn.prepare("SELECT id, name, parent_id, created_at FROM groups")?;
    let groups = stmt
        .query_map([], |r| Ok(SiGroup { id: r.get(0)?, name: r.get(1)?, parent_id: r.get(2)?, created_at: r.get(3)? }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(groups)
}

/// `?, ?, …` for `n` parameters.
fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

/// The jobs filed in `group_ids`.
fn read_jobs_in(conn: &Connection, group_ids: &[&str]) -> Result<Vec<SiJob>, AppError> {
    if group_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT id, title, status, created_at, completed_at, job_dir, group_id, pathway_id, source_ensemble_job_id, \
         source_conformer_index, input_content FROM jobs WHERE group_id IN ({})",
        placeholders(group_ids.len())
    );
    let mut stmt = conn.prepare(&sql)?;
    let jobs = stmt
        .query_map(params_from_iter(group_ids), |r| {
            Ok(SiJob {
                id: r.get(0)?,
                title: r.get(1)?,
                status: r.get(2)?,
                created_at: r.get(3)?,
                completed_at: r.get(4)?,
                job_dir: r.get(5)?,
                group_id: r.get(6)?,
                pathway_id: r.get(7)?,
                source_ensemble_job_id: r.get(8)?,
                source_conformer_index: r.get(9)?,
                input_content: r.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(jobs)
}

/// The `results` rows of `job_ids`, whole (N-MED-3 compares them).
fn read_results(conn: &Connection, job_ids: &[&str]) -> Result<BTreeMap<String, SiResultRow>, AppError> {
    if job_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let sql = format!(
        "SELECT job_id, final_energy_eh, free_energy_g_eh, enthalpy_h_eh, zpe_eh, imaginary_count, data_json, \
         parser_version, parsed_at FROM results WHERE job_id IN ({})",
        placeholders(job_ids.len())
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(job_ids), |r| {
        Ok((
            r.get::<_, String>(0)?,
            SiResultRow {
                final_energy_eh: r.get(1)?,
                free_energy_g_eh: r.get(2)?,
                enthalpy_h_eh: r.get(3)?,
                zpe_eh: r.get(4)?,
                imaginary_count: r.get(5)?,
                data_json: r.get(6)?,
                parser_version: r.get(7)?,
                parsed_at: r.get(8)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Which of `job_ids` are rows of `jobs`.
fn read_existing(conn: &Connection, job_ids: &[&str]) -> Result<BTreeSet<String>, AppError> {
    if job_ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let sql = format!("SELECT id FROM jobs WHERE id IN ({})", placeholders(job_ids.len()));
    let mut stmt = conn.prepare(&sql)?;
    let ids = stmt.query_map(params_from_iter(job_ids), |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// The stored code of each of `job_ids` that has one.
fn read_codes(conn: &Connection, job_ids: &[&str]) -> Result<BTreeMap<String, SiCode>, AppError> {
    let wanted: BTreeSet<&str> = job_ids.iter().copied().collect();
    Ok(read_stored_codes(conn)?.into_iter().filter(|row| wanted.contains(row.job_id.as_str())).map(|row| (row.job_id, row.code)).collect())
}

/// The stale jobs among `job_ids` (`list_stale_jobs_conn`, `commands::reparse`'s own query).
fn read_stale(conn: &Connection, job_ids: &[&str]) -> Result<BTreeMap<String, StaleReason>, AppError> {
    let wanted: BTreeSet<&str> = job_ids.iter().copied().collect();
    Ok(list_stale_jobs_conn(conn)?.jobs.into_iter().filter(|j| wanted.contains(j.job_id.as_str())).map(|j| (j.job_id, j.reason)).collect())
}

/// The top-level units of the tree (A1's [`SiUnit`]s, jobs in folder order), refused if they
/// overlap.
fn units_of(tree: &FolderTree, jobs: &[SiJob]) -> Result<Vec<SiUnit>, AppError> {
    let ordered: Vec<_> = jobs.iter().map(SiJob::ordered).collect();
    let units = tree.units(&ordered);
    check_disjoint(&units)?;
    Ok(units)
}

/// The exported root, its tree in folder order, and the tree's jobs. `NotFound` for an unknown group.
fn read_tree(conn: &Connection, group_id: &str) -> Result<(SiGroup, FolderTree, Vec<SiJob>), AppError> {
    let groups = read_groups(conn)?;
    let root = groups.iter().find(|g| g.id == group_id).cloned().ok_or_else(|| AppError::NotFound(format!("group {group_id}")))?;
    let bare = folder_tree(group_id, &groups, &[]).ok_or_else(|| AppError::NotFound(format!("group {group_id}")))?;
    let group_ids: Vec<&str> = bare.folders.iter().map(|f| f.group_id.as_str()).collect();
    let jobs = read_jobs_in(conn, &group_ids)?;
    let ordered: Vec<_> = jobs.iter().map(SiJob::ordered).collect();
    let tree = folder_tree(group_id, &groups, &ordered).ok_or_else(|| AppError::NotFound(format!("group {group_id}")))?;
    Ok((root, tree, jobs))
}

// --- the plan (read-only) ----------------------------------------------------------------------

/// A stale job of the subtree, as the dialog lists it (item 6, MED-4).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SiStaleJob {
    pub job_id: String,
    pub title: String,
    pub code: Option<String>,
    pub reason: StaleReason,
}

/// What `si_export_plan` returns: per top-level unit, A1's [`UnitPlan`] (counts, held prefixes, the
/// proposal, whether it is allowed and new), and the stale jobs of the subtree. Advisory: the export
/// re-checks everything in its own transaction.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SiPlan {
    pub group_id: String,
    pub group_name: String,
    pub units: Vec<UnitPlan>,
    pub stale: Vec<SiStaleJob>,
}

/// The testable core of [`si_export_plan`]: read-only.
pub(crate) fn si_export_plan_conn(conn: &Connection, group_id: &str) -> Result<SiPlan, AppError> {
    let (root, tree, jobs) = read_tree(conn, group_id)?;
    let units = plan_units(&units_of(&tree, &jobs)?, &read_stored_codes(conn)?);

    let job_ids: Vec<&str> = jobs.iter().map(|j| j.id.as_str()).collect();
    let codes = read_codes(conn, &job_ids)?;
    let stale_reasons = read_stale(conn, &job_ids)?;
    let stale = tree
        .jobs_in_order()
        .into_iter()
        .filter_map(|(j, _)| {
            let job = &jobs[j];
            let reason = *stale_reasons.get(&job.id)?;
            Some(SiStaleJob { job_id: job.id.clone(), title: job.title.clone(), code: codes.get(&job.id).map(ToString::to_string), reason })
        })
        .collect();
    Ok(SiPlan { group_id: root.id, group_name: root.name, units, stale })
}

// --- the export ------------------------------------------------------------------------------------

/// What `export_group_si` was asked: the group, the prefixes per unit, the prefixes confirmed as new
/// numberings, and whether to export despite stale results.
#[derive(Debug, Clone, Default)]
pub(crate) struct SiRequest {
    pub group_id: String,
    pub prefixes: BTreeMap<String, String>,
    pub new_prefixes: Vec<String>,
    pub allow_stale: bool,
}

/// Phase 1's output: the snapshot, the facts derived from it, the codes assigned now, and the stamp
/// that disambiguates the export directory.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub snapshot: SiSnapshot,
    pub facts: Vec<JobFacts>,
    pub new_codes: Vec<NewCode>,
    pub dir_stamp: String,
}

impl Prepared {
    fn job_ids(&self) -> Vec<&str> {
        self.snapshot.jobs.iter().map(|j| j.id.as_str()).collect()
    }

    /// The database side the files describe (N-MED-3).
    fn db_side(&self) -> DbSide {
        DbSide {
            codes: self.snapshot.codes.clone(),
            existing: self.snapshot.jobs.iter().map(|j| j.id.clone()).collect(),
            results: self.snapshot.results.clone(),
        }
    }
}

/// How many stale jobs a refusal names.
const STALE_SHOWN: usize = 10;

/// Phase 1, under the lock (module docs). Every refusal — an unknown group, overlapping units, stale
/// results without `allow_stale`, a job the files could not describe honestly ([`check_jobs`]: an
/// unsafe id, an unknown status, an unreadable stored row, a malformed geometry), and A1's prefix
/// refusals — comes before any write, so a refused export assigns no code.
pub(crate) fn prepare_si_export_conn(conn: &Connection, request: &SiRequest) -> Result<Prepared, AppError> {
    let (root, tree, jobs) = read_tree(conn, &request.group_id)?;
    let units = units_of(&tree, &jobs)?;
    let job_ids: Vec<&str> = jobs.iter().map(|j| j.id.as_str()).collect();

    let stale = read_stale(conn, &job_ids)?;
    if !stale.is_empty() && !request.allow_stale {
        let shown: Vec<&str> = stale.keys().take(STALE_SHOWN).map(String::as_str).collect();
        return Err(AppError::Invalid(format!(
            "{} job(s) in this group have results from an older parser (or a failed parse), so whether their geometry \
             belongs in SI_geometries cannot be assessed: {}{}. Re-parse them first, or export anyway",
            stale.len(),
            shown.join(", "),
            if stale.len() > STALE_SHOWN { ", …" } else { "" }
        )));
    }

    // The assignment writes only `si_codes`, so the results read before it are the snapshot's.
    let results = read_results(conn, &job_ids)?;
    check_jobs(&tree, &jobs, &results).map_err(|e| AppError::Internal(format!("SI export: {e}")))?;

    let new_codes = assign_si_codes_conn(conn, &units, &request.prefixes, &request.new_prefixes)?;
    let codes = read_codes(conn, &job_ids)?;
    let exported_at: String = conn.query_row("SELECT datetime('now')", [], |r| r.get(0))?;
    let dir_stamp: String = conn.query_row("SELECT strftime('%Y%m%dT%H%M%S', 'now')", [], |r| r.get(0))?;

    let snapshot = SiSnapshot { root, tree, jobs, results, codes, stale, exported_at };
    let facts = job_facts(&snapshot).map_err(|e| AppError::Internal(format!("SI export: {e}")))?;
    Ok(Prepared { snapshot, facts, new_codes, dir_stamp })
}

/// Phase 2's output: the export root and each copied job's outcome.
#[derive(Debug, Clone)]
pub(crate) struct Written {
    pub root: PathBuf,
    pub copies: HashMap<String, JobCopy>,
}

/// Write a text file, creating it fresh.
fn write_text(path: &Path, text: &str) -> Result<(), AppError> {
    std::fs::write(path, text).map_err(|e| AppError::Internal(format!("SI export: writing {}: {e}", path.display())))
}

/// Phase 2, without the lock (module docs): the fresh root `{slug(root)}-si-export`, the group
/// directories, each terminal job's curated files and `JOB_INFO.txt`, `SI_geometries/`, `INDEX.csv`,
/// `README.txt`, and — last, built from the copy's outcome — `manifest.json`. A terminal job's copy
/// error fails the export (item 7); a live or dirless job gets no directory.
pub(crate) fn write_si_export(prepared: &Prepared, dest_parent: &Path) -> Result<Written, AppError> {
    let snapshot = &prepared.snapshot;
    let base = format!("{}-si-export", slugify(&snapshot.root.name));
    let root = fresh_export_dir_named(dest_parent, &base, &prepared.dir_stamp)?;
    for folder in snapshot.tree.folders.iter().skip(1) {
        std::fs::create_dir_all(root.join(&folder.rel_dir))?;
    }

    let (mut copies, mut omitted) = (HashMap::new(), HashMap::new());
    let mut rows = Vec::new();
    for f in &prepared.facts {
        let files = match &f.placement {
            Placement::Dir(path) => {
                let job = &snapshot.jobs[f.job];
                let src = Path::new(job.job_dir.as_deref().unwrap_or_default());
                let listing = list_present_files(src);
                let planned = partition_files(&listing.files, &listing.other, &CopyMode::Curated);
                let copy = copy_job_files(&job.id, &job.status, src, &root.join(path), &planned.included)?;
                let count = copy.copied.len();
                write_text(&root.join(path).join("JOB_INFO.txt"), &job_info(&row_values(f, Some(count))))?;
                copies.insert(f.job_id.clone(), copy);
                omitted.insert(f.job_id.clone(), planned.omitted);
                Some(count)
            }
            _ => None,
        };
        if f.placement != Placement::Draft {
            rows.push(row_values(f, files));
        }
    }

    let geometries = root.join("SI_geometries");
    std::fs::create_dir_all(&geometries)?;
    for f in &prepared.facts {
        if let (Some((_, name)), Some(text)) = (&f.geometry, xyz_text(f)) {
            write_text(&geometries.join(name), &text)?;
        }
    }
    write_text(&root.join("INDEX.csv"), &index_csv(&rows))?;
    let stale = stale_without_geometry(snapshot, &prepared.facts);
    write_text(&root.join("README.txt"), &readme(&snapshot.root.name, &snapshot.exported_at, &stale))?;

    let manifest = build_manifest_v2(snapshot, &prepared.facts, |job_id| {
        let copy = copies.get(job_id)?;
        Some(JobFiles {
            included: copy.copied.iter().map(|(name, _)| name.clone()).collect(),
            omitted: omitted.get(job_id).cloned().unwrap_or_default(),
            failed: copy.failed.clone(),
        })
    });
    write_manifest(&root, &manifest)?;
    Ok(Written { root, copies })
}

/// What `export_group_si` returns.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportReport {
    /// The export root that was written.
    pub export_dir: String,
    /// Jobs in the manifest (drafts included).
    pub jobs: usize,
    /// Rows of `INDEX.csv` (every codable job).
    pub coded: usize,
    /// The codes this export assigned, in folder order.
    pub new_codes: Vec<NewCode>,
    /// Files in `SI_geometries/`.
    pub geometries: usize,
    /// Live jobs: a code and a row, no directory.
    pub skipped_live: usize,
    /// Terminal jobs without a job directory: a code and a row, no directory.
    pub no_job_dir: usize,
    pub drafts: usize,
    /// The codes of the stale jobs listed in the README as not assessed (with `allow_stale`).
    pub stale_without_geometry: Vec<String>,
}

fn post_condition_failed(e: String) -> AppError {
    AppError::Internal(format!("SI export post-condition: {e}"))
}

/// Phase 3a, under the lock again (module docs): the database still says what the files say
/// (N-MED-3). Any difference is loud.
pub(crate) fn verify_si_db_side_conn(conn: &Connection, prepared: &Prepared) -> Result<(), AppError> {
    let job_ids = prepared.job_ids();
    let now = DbSide { codes: read_codes(conn, &job_ids)?, existing: read_existing(conn, &job_ids)?, results: read_results(conn, &job_ids)? };
    compare_db_side(&prepared.db_side(), &now).map_err(post_condition_failed)
}

/// Phase 3b, **without** the lock (module docs): every written file read back and compared with the
/// snapshot (item 10). Any failure is loud.
pub(crate) fn verify_si_files(prepared: &Prepared, written: &Written) -> Result<ExportReport, AppError> {
    let failed = post_condition_failed;
    let (root, facts, snapshot) = (&written.root, &prepared.facts, &prepared.snapshot);
    check_manifest(root, facts, &written.copies, snapshot).map_err(failed)?;
    check_group_dirs(root, &snapshot.tree).map_err(failed)?;
    check_index(root, facts, &written.copies).map_err(failed)?;
    check_job_infos(root, facts, &written.copies).map_err(failed)?;
    check_geometries(root, facts, snapshot).map_err(failed)?;

    let count = |p: &dyn Fn(&JobFacts) -> bool| facts.iter().filter(|f| p(f)).count();
    Ok(ExportReport {
        export_dir: root.to_string_lossy().into_owned(),
        jobs: facts.len(),
        coded: count(&|f| f.placement != Placement::Draft),
        new_codes: prepared.new_codes.clone(),
        geometries: count(&|f| f.geometry.is_some()),
        skipped_live: count(&|f| f.placement == Placement::Live),
        no_job_dir: count(&|f| f.placement == Placement::Dirless),
        drafts: count(&|f| f.placement == Placement::Draft),
        stale_without_geometry: stale_without_geometry(&prepared.snapshot, facts).into_iter().map(|(code, _)| code).collect(),
    })
}

/// Where an export may not write (rule #3): inside the managed jobs root, or anywhere under the app's
/// data directory. Injectable so the tests use scratch roots and never the real ones.
#[derive(Debug, Clone)]
pub(crate) struct ExportGuards {
    pub jobs_root: PathBuf,
    pub app_data_root: Option<PathBuf>,
}

impl ExportGuards {
    fn real() -> ExportGuards {
        ExportGuards { jobs_root: managed_jobs_root(), app_data_root: app_data_root() }
    }

    fn check(&self, dest_parent: &Path) -> Result<(), AppError> {
        reject_if_in_jobs_root(&self.jobs_root, dest_parent)?;
        match &self.app_data_root {
            Some(app_root) => reject_if_under_app_root(dest_parent, app_root),
            None => Ok(()),
        }
    }
}

/// A phase of an export run without the `DbState` lock, announced to [`export_group_si_with`]'s
/// observer as it starts (the tests check the lock is free in each).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnlockedPhase {
    /// Phase 2: the copy and the writing of the files.
    Copy,
    /// Phase 3b: every written file read back.
    ReadBack,
}

/// The three phases with the lock taken and released around the copy and the read-back (module
/// docs). The guards run first, before anything is read or written. `observe` is told when each
/// unlocked phase starts (production passes a no-op).
pub(crate) fn export_group_si_with(
    db: &DbState,
    request: &SiRequest,
    dest_parent: &Path,
    guards: &ExportGuards,
    observe: &dyn Fn(UnlockedPhase),
) -> Result<ExportReport, AppError> {
    guards.check(dest_parent)?;
    let prepared = {
        let conn = db.lock()?;
        prepare_si_export_conn(&conn, request)?
    };
    observe(UnlockedPhase::Copy);
    let written = write_si_export(&prepared, dest_parent)?;
    {
        let conn = db.lock()?;
        verify_si_db_side_conn(&conn, &prepared)?;
    }
    observe(UnlockedPhase::ReadBack);
    verify_si_files(&prepared, &written)
}

// --- one SI run at a time -----------------------------------------------------------------------

/// The one flag the SI export and the code import share: held while either runs (released when its
/// guard drops, also on a panic).
pub(crate) static SI_RUN_RUNNING: AtomicBool = AtomicBool::new(false);

/// The refusal of a second SI export or code import while one runs.
pub(crate) const SI_RUN_REFUSAL: &str = "an SI export or a code import is already running; wait for it to finish";

/// Claim the SI run flag, or refuse with [`SI_RUN_REFUSAL`]. Both `export_group_si` and
/// `import_si_codes` call this before they start their background task.
pub(crate) fn claim_si_run() -> Result<BulkRunGuard, AppError> {
    BulkRunGuard::acquire_or(&SI_RUN_RUNNING, SI_RUN_REFUSAL)
}

// --- the typed-prefix check (read-only) -------------------------------------------------------

/// The existing job outside the unit that holds the typed prefix: its id, its code, and its group
/// path from its project root (empty when it is in no group).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrefixHolder {
    pub job_id: String,
    pub code: String,
    pub group_path: Vec<String>,
}

/// What `si_check_prefix` answers (ADR-021 B12 amendment, Part B additions).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrefixCheck {
    pub unit_id: String,
    /// The text as typed.
    pub typed: String,
    /// The prefix after upper-casing, `None` when it is not 1-8 of `A-Z0-9`.
    pub prefix: Option<String>,
    /// Whether the per-unit rule lets this unit take the prefix.
    pub allowed: bool,
    /// Whether the prefix has no row at all: taking it starts a new numbering (the dialog's tick).
    pub new: bool,
    /// When not allowed, the export's own refusal text for this prefix (the `SiRefusal` the export
    /// would return, without the `invalid input:` prefix).
    pub refusal: Option<String>,
    /// When another job holds the prefix, that job.
    pub holder: Option<PrefixHolder>,
}

/// A group's names from its project root down to it, by a bounded upward walk (a cycle cannot loop).
fn group_path(groups: &[SiGroup], group_id: &str) -> Vec<String> {
    let by_id: HashMap<&str, &SiGroup> = groups.iter().map(|g| (g.id.as_str(), g)).collect();
    let mut path = Vec::new();
    let mut at = by_id.get(group_id).copied();
    while let Some(group) = at {
        if path.len() > groups.len() {
            break;
        }
        path.push(group.name.clone());
        at = group.parent_id.as_deref().and_then(|p| by_id.get(p).copied());
    }
    path.reverse();
    path
}

/// The testable core of [`si_check_prefix`]: the export's per-unit rule (`check_candidate`) on the
/// stored rows, with the holder's code read from `si_codes` and its group path from `jobs`. A
/// malformed prefix is an answer (not allowed, with the export's refusal text); an unknown group or
/// unit is an error, as in the export.
pub(crate) fn si_check_prefix_conn(conn: &Connection, group_id: &str, unit_id: &str, typed: &str) -> Result<PrefixCheck, AppError> {
    let (_, tree, jobs) = read_tree(conn, group_id)?;
    let units = units_of(&tree, &jobs)?;
    let stored = read_stored_codes(conn)?;
    let answer = |prefix: Option<String>, allowed: bool, new: bool, refusal: Option<String>, holder: Option<PrefixHolder>| PrefixCheck {
        unit_id: unit_id.to_string(),
        typed: typed.to_string(),
        prefix,
        allowed,
        new,
        refusal,
        holder,
    };
    let candidate = match check_candidate(&units, &stored, unit_id, typed) {
        Ok(candidate) => candidate,
        Err(refusal @ SiRefusal::MalformedPrefix { .. }) => return Ok(answer(None, false, false, Some(refusal.to_string()), None)),
        Err(other) => return Err(other.into()),
    };
    let Some(holder_job_id) = candidate.blocked_by_job else {
        return Ok(answer(Some(candidate.prefix.to_string()), candidate.allowed, candidate.new, None, None));
    };
    let holder_code = stored
        .iter()
        .find(|row| row.job_id == holder_job_id)
        .map(|row| row.code.clone())
        .ok_or_else(|| AppError::Internal(format!("job {holder_job_id} holds prefix {} but its code was not read", candidate.prefix)))?;
    let holder_group: Option<String> =
        conn.query_row("SELECT group_id FROM jobs WHERE id = ?1", [&holder_job_id], |r| r.get(0)).map_err(AppError::from)?;
    let groups = read_groups(conn)?;
    let unit_name = units.iter().find(|u| u.unit_id == unit_id).map(|u| u.name.clone()).unwrap_or_default();
    let refusal = SiRefusal::PrefixHeldOutside {
        unit_id: unit_id.to_string(),
        unit_name,
        prefix: candidate.prefix.clone(),
        holder_job_id: holder_job_id.clone(),
        holder_code: holder_code.clone(),
    };
    let holder = PrefixHolder { job_id: holder_job_id, code: holder_code.to_string(), group_path: holder_group.map(|g| group_path(&groups, &g)).unwrap_or_default() };
    Ok(answer(Some(candidate.prefix.to_string()), false, candidate.new, Some(refusal.to_string()), Some(holder)))
}

// --- the commands --------------------------------------------------------------------------------

/// The "For SI…" dialog's plan for a group (ADR-021 B12 amendment, Commands): per top-level unit the
/// coded / uncoded counts, the held prefixes and the proposal; the stale jobs. Read-only.
#[tauri::command]
pub fn si_export_plan(db: State<'_, DbState>, group_id: String) -> Result<SiPlan, AppError> {
    let conn = db.lock()?;
    si_export_plan_conn(&conn, &group_id)
}

/// The "For SI…" dialog's check of a typed prefix for one unit (ADR-021 B12 amendment, Part B
/// additions): the export's own per-unit rule on the current database state. Advisory — the state
/// can change before the export, which re-validates and refuses before any write. Read-only.
#[tauri::command]
pub fn si_check_prefix(db: State<'_, DbState>, group_id: String, unit_id: String, typed: String) -> Result<PrefixCheck, AppError> {
    let conn = db.lock()?;
    si_check_prefix_conn(&conn, &group_id, &unit_id, &typed)
}

/// Export a group for a paper's SI (ADR-021 B12 amendment): codes assigned to its uncoded jobs, the
/// nested tree, `INDEX.csv`, `SI_geometries/`, `README.txt`, `manifest.json` (v2). `prefixes` maps a
/// top-level unit's id (the group's own id for its direct jobs) to a prefix; `new_prefixes` confirms
/// the prefixes that start a new numbering; `allow_stale` exports despite stale results. Runs off the
/// IPC thread; refused while another SI export or code import runs ([`claim_si_run`]).
#[tauri::command]
pub async fn export_group_si(
    app: AppHandle,
    group_id: String,
    dest_parent: String,
    prefixes: BTreeMap<String, String>,
    new_prefixes: Vec<String>,
    allow_stale: bool,
) -> Result<ExportReport, AppError> {
    let guard = claim_si_run()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let db = app.state::<DbState>();
        let request = SiRequest { group_id, prefixes, new_prefixes, allow_stale };
        export_group_si_with(&db, &request, Path::new(&dest_parent), &ExportGuards::real(), &|_| {})
    })
    .await
    .map_err(|e| AppError::Internal(format!("SI export: the background task failed: {e}")))?
}

#[cfg(test)]
mod tests;
