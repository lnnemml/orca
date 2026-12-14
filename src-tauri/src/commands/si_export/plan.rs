//! The snapshot an SI export is written from, and the per-job facts every file says (ADR-021 B12
//! amendment, items 5–9). Pure: the wiring reads the rows under the `DbState` lock into a
//! [`SiSnapshot`]; [`job_facts`] derives, once, what `INDEX.csv`, `JOB_INFO.txt`, the xyz and the
//! manifest say about each job; the post-condition compares the written files with the same facts
//! and the snapshot with a fresh read of the database (N-MED-3).

use std::collections::BTreeMap;

use crate::commands::reparse::StaleReason;
use crate::commands::si_codes::SiCode;
use crate::commands::si_export::classify::{has_geom_constraints, kind_of, method_of, qualifies, Kind, StoredView};
use crate::commands::si_export::layout::{is_path_safe_id, job_dir_name, xyz_file_name, FolderTree, OrderedJob, SiGroup};
use crate::models::job::JobStatus;
use crate::results::FinalGeometry;

/// A job row, every column the SI export reads.
#[derive(Debug, Clone, PartialEq)]
pub struct SiJob {
    pub id: String,
    pub title: String,
    pub status: String,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub job_dir: Option<String>,
    pub group_id: String,
    pub pathway_id: Option<String>,
    pub source_ensemble_job_id: Option<String>,
    pub source_conformer_index: Option<i64>,
    pub input_content: String,
}

impl SiJob {
    pub fn ordered(&self) -> OrderedJob {
        OrderedJob { id: self.id.clone(), group_id: self.group_id.clone(), created_at: self.created_at.clone(), status: self.status.clone() }
    }
}

/// A `results` row as stored, kept whole: the export writes from it, and the post-condition
/// compares it with a re-read (a re-parse during the copy changes `parsed_at` at least).
#[derive(Debug, Clone, PartialEq)]
pub struct SiResultRow {
    pub final_energy_eh: Option<f64>,
    pub free_energy_g_eh: Option<f64>,
    pub enthalpy_h_eh: Option<f64>,
    pub zpe_eh: Option<f64>,
    pub imaginary_count: Option<i64>,
    pub data_json: String,
    pub parser_version: i64,
    pub parsed_at: String,
}

/// What the export read under the lock: the tree, the jobs, their results rows and codes, and the
/// stale jobs of the subtree.
#[derive(Debug, Clone)]
pub struct SiSnapshot {
    pub root: SiGroup,
    pub tree: FolderTree,
    /// The subtree's jobs; [`FolderTree`]'s job indices point here.
    pub jobs: Vec<SiJob>,
    /// The `results` row of each job that has one, by job id.
    pub results: BTreeMap<String, SiResultRow>,
    /// The code of each coded job of the subtree, by job id.
    pub codes: BTreeMap<String, SiCode>,
    /// The subtree's stale jobs (`list_stale_jobs_conn`), by job id.
    pub stale: BTreeMap<String, StaleReason>,
    pub exported_at: String,
}

/// Where a job goes in the tree (items 3 and 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// `status = 'draft'`: no code, no directory, not in `INDEX.csv` (in the manifest).
    Draft,
    /// `queued` / `running` / `cancelling`: a code and an INDEX row, no directory, no files.
    Live,
    /// A terminal job whose `job_dir` is NULL: a code and an INDEX row, no directory.
    Dirless,
    /// A terminal job with a directory: its path relative to the export root.
    Dir(String),
}

impl Placement {
    /// The relative directory, if the job gets one.
    pub fn dir(&self) -> Option<&str> {
        match self {
            Placement::Dir(path) => Some(path),
            _ => None,
        }
    }
}

/// Everything the written files say about one job, derived once from the snapshot.
#[derive(Debug, Clone)]
pub struct JobFacts {
    /// The index of the job in [`SiSnapshot::jobs`].
    pub job: usize,
    /// `None` for a draft only.
    pub code: Option<SiCode>,
    pub job_id: String,
    pub title: String,
    /// Group names from the exported root's own name down to the job's group.
    pub group_path: Vec<String>,
    pub status: String,
    pub method: String,
    pub e_eh: Option<f64>,
    pub g_eh: Option<f64>,
    pub h_eh: Option<f64>,
    pub zpe_eh: Option<f64>,
    pub t_k: Option<f64>,
    pub n_imag: Option<i64>,
    pub converged: Option<bool>,
    pub constrained: bool,
    pub kind: Option<Kind>,
    pub created_utc: String,
    pub completed_utc: Option<String>,
    pub placement: Placement,
    /// The stored final geometry (Å) and its file name in `SI_geometries/`, iff the job qualifies.
    pub geometry: Option<(FinalGeometry, String)>,
}

impl JobFacts {
    /// `group` (item 5): the group path joined by ` / `.
    pub fn group(&self) -> String {
        self.group_path.join(" / ")
    }
}

/// What [`check_job`] reads of one job, once: its status, its stored view and whether it qualifies
/// for `SI_geometries/`.
struct Checked {
    status: JobStatus,
    view: Option<StoredView>,
    qualifying: bool,
}

/// The integrity refusals of one job that do not depend on its code: an id unsafe in a file name, an
/// unknown status, a stored row that cannot be read, a qualifying geometry whose element and
/// coordinate counts differ. Each names the job; each would otherwise be written as something it is
/// not.
fn check_job(job: &SiJob, result: Option<&SiResultRow>) -> Result<Checked, String> {
    let named = |what: String| format!("job {} ({:?}): {what}", job.id, job.title);
    if !is_path_safe_id(&job.id) {
        return Err(named("its id is not safe in a file name".into()));
    }
    let status = JobStatus::from_db(&job.status).map_err(|e| named(e.to_string()))?;
    let view = result.map(|r| StoredView::parse(&r.data_json)).transpose().map_err(named)?;
    let qualifying = qualifies(&job.status, &job.input_content, view.as_ref());
    if let Some(g) = view.as_ref().and_then(|v| v.final_geometry.as_ref()).filter(|_| qualifying) {
        if g.elements.len() != g.xyz_angstrom.len() {
            return Err(named(format!("its stored final geometry has {} elements but {} coordinates", g.elements.len(), g.xyz_angstrom.len())));
        }
    }
    Ok(Checked { status, view, qualifying })
}

/// Every job's integrity refusals ([`check_job`]) over the rows read under the lock, **before any code
/// is assigned** (Part A verifier LOW-4): a refused export assigns nothing. [`job_facts`] repeats the
/// same checks on the snapshot it derives from.
pub fn check_jobs(tree: &FolderTree, jobs: &[SiJob], results: &BTreeMap<String, SiResultRow>) -> Result<(), String> {
    for (j, _) in tree.jobs_in_order() {
        let job = &jobs[j];
        check_job(job, results.get(&job.id))?;
    }
    Ok(())
}

/// The facts of every job of the snapshot, in folder order (drafts included; they are in the
/// manifest). Refuses — naming the job — what [`check_job`] refuses and a codable job without a code:
/// each would otherwise be written as something it is not.
pub fn job_facts(snapshot: &SiSnapshot) -> Result<Vec<JobFacts>, String> {
    let mut facts = Vec::new();
    for (j, f) in snapshot.tree.jobs_in_order() {
        let job = &snapshot.jobs[j];
        let folder = &snapshot.tree.folders[f];
        let named = |what: String| format!("job {} ({:?}): {what}", job.id, job.title);
        let result = snapshot.results.get(&job.id);
        let Checked { status, view, qualifying } = check_job(job, result)?;
        let code = snapshot.codes.get(&job.id).cloned();
        if status != JobStatus::Draft && code.is_none() {
            return Err(named("it has no code after the assignment".into()));
        }

        let placement = match (status, &code, &job.job_dir) {
            (JobStatus::Draft, _, _) => Placement::Draft,
            (JobStatus::Queued | JobStatus::Running | JobStatus::Cancelling, _, _) => Placement::Live,
            (_, _, None) => Placement::Dirless,
            (_, Some(code), Some(_)) => {
                let name = job_dir_name(code, &job.title, &job.id);
                Placement::Dir(if folder.rel_dir.is_empty() { name } else { format!("{}/{name}", folder.rel_dir) })
            }
            (_, None, Some(_)) => return Err(named("it has no code after the assignment".into())),
        };

        let geometry = match (qualifying, &code, view.as_ref().and_then(|v| v.final_geometry.clone())) {
            (true, Some(code), Some(g)) => Some((g, xyz_file_name(code, &job.title, &job.id))),
            _ => None,
        };

        facts.push(JobFacts {
            job: j,
            code,
            job_id: job.id.clone(),
            title: job.title.clone(),
            group_path: folder.path_names.clone(),
            status: job.status.clone(),
            method: method_of(&job.input_content),
            e_eh: result.and_then(|r| r.final_energy_eh),
            g_eh: result.and_then(|r| r.free_energy_g_eh),
            h_eh: result.and_then(|r| r.enthalpy_h_eh),
            zpe_eh: result.and_then(|r| r.zpe_eh),
            t_k: view.as_ref().and_then(StoredView::temperature_k),
            n_imag: result.and_then(|r| r.imaginary_count),
            converged: view.as_ref().and_then(|v| v.converged),
            constrained: has_geom_constraints(&job.input_content),
            kind: kind_of(qualifying, &job.input_content),
            created_utc: job.created_at.clone(),
            completed_utc: job.completed_at.clone(),
            placement,
            geometry,
        });
    }
    Ok(facts)
}

/// The stale jobs that have no xyz, by code, with their reason — the README's "not assessed" list
/// (MED-4, N-MED-2). A stale job that qualified is not in it.
pub fn stale_without_geometry(snapshot: &SiSnapshot, facts: &[JobFacts]) -> Vec<(String, StaleReason)> {
    facts
        .iter()
        .filter(|f| f.geometry.is_none())
        .filter_map(|f| Some((f.code.as_ref()?.to_string(), *snapshot.stale.get(&f.job_id)?)))
        .collect()
}
