//! `ManifestV2` — the SI export's manifest (ADR-021 B12 amendment, item 9). Every `ManifestV1` field
//! (with the three thermochemistry results), and: `exported_dir` nullable (a draft, a live or a
//! dirless job has no directory), the job's `code`, `kind` and `constrained`, the results'
//! `temperature_k` and `converged`, and the files' `skipped_live` / `no_job_dir`. Its two notes
//! replace the v1 honesty note. As in v1, no field is skipped when null: a null is written `null`.

use serde::{Deserialize, Serialize};

use crate::commands::export_group::{CopyMode, FailedFile, ManifestLineage, ManifestSource};
use crate::commands::si_export::plan::{JobFacts, Placement, SiSnapshot};

/// The two notes of every `ManifestV2`, verbatim (item 9).
pub const SI_NOTES: [&str; 2] = [
    "Order = folder order: the group tree from the export root, a group's own jobs (by creation time) before its \
     sub-groups (by name). Structure = group tree + pathway membership. The fine OptTS/NEB/connectivity source \
     lineage is not persisted and is NOT asserted here.",
    "Codes are assigned once and never reused; a code names a calculation, not a folder.",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestResultsV2 {
    pub energy_eh: Option<f64>,
    pub imaginary_count: Option<i64>,
    pub zpe_eh: Option<f64>,
    pub enthalpy_h_eh: Option<f64>,
    pub free_energy_g_eh: Option<f64>,
    pub temperature_k: Option<f64>,
    pub converged: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestFilesV2 {
    pub included: Vec<String>,
    pub omitted: Vec<String>,
    pub failed: Vec<FailedFile>,
    /// A live job: nothing copied (item 7).
    pub skipped_live: bool,
    /// The job has no `job_dir`.
    pub no_job_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestJobV2 {
    /// The job directory relative to the export root (`/`-separated); null for a draft, a live or a
    /// dirless job.
    pub exported_dir: Option<String>,
    pub uuid: String,
    pub display_name: String,
    /// Always null, as in v1: there is no job-type column.
    pub job_type: Option<String>,
    pub status: String,
    pub created_at: String,
    pub group_path: Vec<String>,
    pub pathway_id: Option<String>,
    pub lineage: ManifestLineage,
    /// `None` when the job has no results row — never a fabricated zero.
    pub results: Option<ManifestResultsV2>,
    pub files: ManifestFilesV2,
    /// Always null (ADR-021 Decision 1).
    pub computed_identity: Option<serde_json::Value>,
    /// Null for a draft only.
    pub code: Option<String>,
    /// `ts` / `min` for a job in `SI_geometries/`, else null.
    pub kind: Option<String>,
    pub constrained: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestV2 {
    pub manifest_version: u32,
    pub exported_at: String,
    pub copy_mode: CopyMode,
    pub source: ManifestSource,
    pub jobs: Vec<ManifestJobV2>,
    pub notes: Vec<String>,
}

/// What the copy did for one job: the files that arrived (`included`), the ones listed but not
/// copied (`omitted`) and the ones that failed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JobFiles {
    pub included: Vec<String>,
    pub omitted: Vec<String>,
    pub failed: Vec<FailedFile>,
}

/// The manifest of an SI export, built after the copy from the facts and the copy's outcome
/// (`files_of(job_id)`; `None` for a job that got no directory).
pub fn build_manifest_v2(snapshot: &SiSnapshot, facts: &[JobFacts], files_of: impl Fn(&str) -> Option<JobFiles>) -> ManifestV2 {
    let jobs = facts
        .iter()
        .map(|f| {
            let job = &snapshot.jobs[f.job];
            let files = files_of(&f.job_id).unwrap_or_default();
            ManifestJobV2 {
                exported_dir: f.placement.dir().map(str::to_string),
                uuid: f.job_id.clone(),
                display_name: f.title.clone(),
                job_type: None,
                status: f.status.clone(),
                created_at: f.created_utc.clone(),
                group_path: f.group_path.clone(),
                pathway_id: job.pathway_id.clone(),
                lineage: ManifestLineage {
                    source_ensemble_job_id: job.source_ensemble_job_id.clone(),
                    source_conformer_index: job.source_conformer_index,
                },
                results: snapshot.results.get(&f.job_id).map(|_| ManifestResultsV2 {
                    energy_eh: f.e_eh,
                    imaginary_count: f.n_imag,
                    zpe_eh: f.zpe_eh,
                    enthalpy_h_eh: f.h_eh,
                    free_energy_g_eh: f.g_eh,
                    temperature_k: f.t_k,
                    converged: f.converged,
                }),
                files: ManifestFilesV2 {
                    included: files.included,
                    omitted: files.omitted,
                    failed: files.failed,
                    skipped_live: f.placement == Placement::Live,
                    no_job_dir: job.job_dir.is_none(),
                },
                computed_identity: None,
                code: f.code.as_ref().map(ToString::to_string),
                kind: f.kind.map(|k| k.as_str().to_string()),
                constrained: f.constrained,
            }
        })
        .collect();
    ManifestV2 {
        manifest_version: 2,
        exported_at: snapshot.exported_at.clone(),
        copy_mode: CopyMode::Curated,
        source: ManifestSource { group_id: Some(snapshot.root.id.clone()), group_name: Some(snapshot.root.name.clone()) },
        jobs,
        notes: SI_NOTES.iter().map(|n| n.to_string()).collect(),
    }
}
