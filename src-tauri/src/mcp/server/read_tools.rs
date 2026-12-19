//! The fifteen read tools registered in the `rmcp` service (ADR-027 decision 7; M2 amendment, items
//! 1, 7 and 8; unit M2b Part B; the W1-M amendment's `compare_geometry`, `get_mode`, `list_molecules`
//! and `get_goat_ensemble`; ADR-032's `get_profile`). With `get_grant` (`service.rs`) and
//! `wait_for_jobs` (`m3b_tools.rs`) they are the seventeen reads of `reads::TOOL_KINDS`. Each tool is a thin shell over its core in [`crate::mcp::tools`]: typed
//! arguments, the core's call with the right lock, and [`respond`].
//!
//! **Arguments.** Each tool takes one struct with `deny_unknown_fields`, so a misspelt or unknown
//! argument is a tool error, never silently ignored; `list_run_targets` takes the empty
//! [`NoArgs`]. The schema bounds every string and integer the core bounds (the core still clamps or
//! refuses on its own; the schema is advice to the client).
//!
//! **Threads and the lock** (decision 1; M2 amendment, item 5; `tauri-core.md`'s threading rule).
//! Every core runs on Tauri's blocking pool ([`on_blocking_pool`]), never on an async worker:
//! - a database read locks `DbState` **once**, for that read, inside the blocking task
//!   ([`McpService::with_db`]); no guard lives across an `.await`;
//! - `memory_estimate` takes no lock here: its core locks `DbState` itself (twice, briefly);
//! - `read_output` locks only to read the job's `output.out` path ([`output_path`]); the guard is
//!   dropped before the file is read ([`read_output_at`]);
//! - `get_geometry`, `measure` and `compare_geometry` on a `scan:`, `neb:`, `goat:` or `irc:F|B`
//!   source hold the lock across the resolver's bounded, size-capped file reads of that job's
//!   directory, as the app's own commands that read them do (an `irc:F|B` end's detail is read from
//!   the stored results under the same hold). That is allowed: only an `.await` under the lock is forbidden;
//! - `get_mode` reads the jobs' stored results under the lock and each job's `input.hess` masses after
//!   it is released; `get_goat_ensemble` reads the job row under the lock and the ensemble and the
//!   streamed `output.out` after it; `get_profile` reads every member's row in one statement under one
//!   hold and each member's bounded `output.out` head and tail after it is released.
//!
//! **What the client receives** ([`respond`]). A result is the core's value as compact JSON, every
//! field kept (`withheld_fields`, the truncation flags), and checked once more against
//! [`RESULT_CAP_BYTES`] as it leaves (rule #9 at the process boundary): over it, the call is a
//! tool error, never served. A [`ToolError`] is a tool error whose text is the error's own message
//! (the cores already echo input cut to 200 bytes and cut a refusal to 600), cut to
//! [`REFUSAL_MAX_BYTES`] again; it never adds the arguments.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router, ErrorData};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::service::{recovery_sentence, McpService};
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::mcp::tools::compare::compare_geometry;
use crate::mcp::tools::geometry::{get_geometry, measure};
use crate::mcp::tools::goat::{goat_ensemble_at, goat_job_conn, GoatEnsembleView};
use crate::mcp::tools::mode::{get_mode_of, hess_masses, mode_job_conn, outside_hess_frame, CompareTo, GetModeView, ReadModeJob};
use crate::mcp::tools::molecules::list_molecules;
use crate::mcp::tools::groups::{list_groups, GroupsQuery};
use crate::mcp::tools::jobs::{get_job, list_jobs, JobFilter};
use crate::mcp::tools::manual::search_manual;
use crate::mcp::tools::memory::memory_estimate;
use crate::mcp::tools::output::{output_path, read_output_at, OutputRequest};
use crate::mcp::tools::profile::{get_profile_with, ProfileAnswer};
use crate::mcp::tools::results::get_results;
use crate::mcp::tools::targets::list_run_targets;
use crate::mcp::tools::{clip, result_text, size_of_text, ToolError, REFUSAL_MAX_BYTES, RESULT_CAP_BYTES};

// ----- descriptions -----

/// What `requested_target` means, word for word in both job tools (ADR-027 M4c amendment, item 5; M4d
/// amendment, item 5: where the draft will run, which is Claude's request unless Anton retargeted it).
/// The descriptions are what the client reads; the Rust doc comments on `JobSummary` and `JobView`
/// never reach it. No `). ` may come before the meaning's end: the test's `meaning()` cuts there.
macro_rules! requested_target_meaning {
    () => {
        "requested_target: where it will run: `local` or a profile id; Claude's request unless Anton changed \
         it (a retarget reason then names the original); null for a job Claude did not create, or one \
         created before targets were stored (origin = 'mcp'; it cannot be run). "
    };
}

/// What `target_profile_id` means (ADR-027 M4c amendment, item 5); `get_job` serves the
/// `remote_host` it points to, `list_jobs` does not.
macro_rules! target_profile_id_meaning {
    ($remote_host:literal) => {
        concat!(
            "target_profile_id: the server profile it was submitted to; null = not submitted, or ran on ",
            "this machine (see ",
            $remote_host,
            "). "
        )
    };
}

/// What `source_ref` and `source_note` mean, word for word in both job tools (ADR-031 L5; ADR-027
/// amendment 2). A job is in one of three states: a ref (Recorded), a note (Unrecorded) or neither.
/// `$cut` says what each tool does with a long value: `list_jobs` may cut it (ending in `…`, the page
/// cap), `get_job` gives the full ref.
macro_rules! lineage_meaning {
    ($cut:literal) => {
        concat!(
            "source_ref: the source its coordinates were checked equal to, else null; source_note: why a ",
            "claimed source was not recorded, else null. ",
            $cut,
            " "
        )
    };
}

pub(super) const LIST_JOBS: &str = concat!(
    "OrcaStudio's jobs, newest first: id, title, status, origin (user or mcp), group, times (UTC), ",
    "energy (Eh), error excerpt, and ",
    requested_target_meaning!(),
    target_profile_id_meaning!("get_job's remote_host"),
    lineage_meaning!("Here either may be cut, ending in …; get_job gives the full ref."),
    "run_s: the real run time in seconds (start to exit on one clock). ",
    "Filter by status, origin or group_id; page with offset and limit (default 20, at most 40) and ",
    "next_offset. Coordinate-like text is withheld, named in withheld_fields. ",
    recovery_sentence!()
);

pub(super) const GET_JOB: &str = concat!(
    "One job: status, origin, times (UTC), energy (Eh), wall time (s), header, atom count, ",
    "charge, multiplicity, notices, error, MCP reasons. ",
    requested_target_meaning!(),
    target_profile_id_meaning!("remote_host"),
    lineage_meaning!("source_ref is given in full."),
    "run_started_at_utc / run_ended_at_utc / run_s are the job's real run, both ends on the clock named by ",
    "run_clock (laptop or server); never subtract them from any other time. ",
    "retry_of / retried_as: automatic-retry links, else null. ",
    "Header rebuilt from the parsed input: values outside the display allowlist are not shown, ",
    "geometry only as markers, never the coordinate block. Coordinate-like text is withheld (withheld_fields). ",
    recovery_sentence!()
);

const GET_RESULTS: &str = concat!(
    "A bounded summary of a job's parsed results; every number names its unit in its field name: ",
    "final energy (Eh), converged, imaginary modes (cm-1, IR km/mol, and imaginary_mode_indices, the ",
    "mode_index get_mode takes), thermochemistry (Eh, K), the ",
    "relaxed-scan profile (Å or degrees, Eh) and the NEB summary (Å, Eh). Each list is capped and ",
    "states its full count; parsed: false says why there are no results. ",
    recovery_sentence!()
);

pub(super) const GET_GEOMETRY: &str = concat!(
    "A stored geometry as xyz text (Å), with charge, multiplicity and their source. source is ",
    "job:<id>, job:<id>/scan:<k>, job:<id>/neb:<k|ts>, job:<id>/goat:<k>, job:<id>/irc:F|B|TS or ",
    "molecule:<id>; a job source needs a job that finished successfully. An irc:F|B end adds ",
    "irc_end: end, verdict, frames, end_minus_ts_eh and _kcal_mol (end_minus_ts < 0 means the end ",
    "lies below the TS), max_ and rms_grad_eh_per_bohr, or detail_absent saying why they are missing. ",
    "Atom indices here and in measure are 0-based (the first atom is 0). Refused above 600 atoms: ",
    "use measure instead. ",
    recovery_sentence!()
);

pub(super) const MEASURE: &str = concat!(
    "A distance (Å), angle (degrees, 0 to 180, the middle index is the vertex) or dihedral (degrees, ",
    "0 to 360) on a stored geometry, by 2, 3 or 4 atom indices, 0-based (the first atom is 0), in ",
    "ASE's convention. Quote this number rather than computing it. Degenerate input (an index out of ",
    "range, a repeated index, coincident atoms, collinear atoms in a dihedral) is refused. source and ",
    "irc_end as in get_geometry. ",
    recovery_sentence!()
);

const READ_OUTPUT: &str = concat!(
    "A bounded tail or search of a job's output.out, never the whole file. Without query: the last ",
    "lines (default 100, at most 400, from the last 256 KiB). With query: a search, a literal ",
    "substring or a regular expression (regex: true), 20 matches by default and at most 50, up to 3 ",
    "context lines, paged with offset and next_offset (every match is reachable; total_match_count ",
    "counts them all). Long lines are cut, and the result says when it cut or stopped. ",
    recovery_sentence!()
);

const SEARCH_MANUAL: &str = concat!(
    "Full-text search of the indexed ORCA manual: each hit's section_id, file, anchor, title, ",
    "breadcrumb and a snippet with the match between « and ». 10 hits by default, at most 20; ",
    "bm25_score is dimensionless, lower is a better match. ",
    recovery_sentence!()
);

const LIST_RUN_TARGETS: &str = concat!(
    "Where a job can run: this machine (\"local\") and each server profile, with whether it is a ",
    "run target and why not, its availability window (HH:MM-HH:MM, the laptop's local time) and ",
    "whether now is inside it. Reachability is \"unknown\" for every server. ",
    recovery_sentence!()
);

const MEMORY_ESTIMATE: &str = concat!(
    "The memory and disk check a job with this input header would get on a target (\"local\", a ",
    "server profile id, or a profile name that is unique, from list_run_targets), with the %maxcore ",
    "the app would set (MiB). Leave ",
    "%maxcore out of the header: the app sets it. verdict is Fits only when every fact is known and ",
    "nothing warns. ",
    recovery_sentence!()
);

const LIST_GROUPS: &str = concat!(
    "Job groups in creation order, one page at a time (default 50, at most 50): id, name, parent_id ",
    "(null for a project, a top-level group), project_id, path (the names from the project down, ",
    "cut at 360 bytes, path_truncated) and creation time (UTC). Filters: name_contains (ASCII ",
    "case-insensitive substring), name_equals (exact name: a duplicate check in one call), project (a ",
    "project's id), path_contains (words in path order, each inside a segment at or after the ",
    "previous word's, case- and NFKC-insensitive: k+ finds K⁺). total_count counts the matches. ",
    recovery_sentence!()
);

pub(super) const COMPARE_GEOMETRY: &str = concat!(
    "Compares two stored geometries a and b (sources, and a_/b_irc_end, as in get_geometry) atom by ",
    "atom, 0-based: ",
    "rmsd_ang after superposing b on a (rotation_determined false for <3 or collinear atoms), ",
    "max_abs_distance_delta_ang with its pair_indices, and pairs that became bonded or not ",
    "(d < 1.2 x the covalent radius sum; distances Å) in bonds_formed/broken, s-block contacts ",
    "(Li..Ba) apart in cation_contacts_formed/broken, at most 50 each with a _count. Without atoms ",
    "the element sequences must match; atoms (at most 600) compares a common part. Measurements, ",
    "not verdicts. ",
    recovery_sentence!()
);

const GET_MODE: &str = concat!(
    "One normal mode of a job:<id> with a frequency calculation. mode_index counts the trans/rot ",
    "zero modes (get_results lists imaginary_mode_indices); a zero mode is refused. Returns ",
    "frequency_cm1, each atom's share of the squared displacement (>= 0.001, at most 100, ",
    "omitted_share), group shares, the Cartesian displacement on include_vector. compare_to ",
    "{source, mode_index, atoms} gives abs_cos in mass-weighted coordinates after superposing, with ",
    "rmsd_ang and share_on_atoms; refused for NEB or UseSym jobs, without a .hess, or if the ",
    "modes fail their orthogonality check. ",
    recovery_sentence!()
);

const LIST_MOLECULES: &str = concat!(
    "Stored molecules, reagents included, newest first, so one can be used as molecule:<id> (names ",
    "are not unique): id, name, charge, multiplicity and its source, atom_count and Hill formula ",
    "from the stored xyz (null if it does not read), creation time (UTC), is_reagent. ",
    "name_contains filters by substring (ASCII case-insensitive; % and _ match themselves). Page with ",
    "offset and limit (default 50, at most 80) and next_offset. ",
    recovery_sentence!()
);

const GET_GOAT_ENSEMBLE: &str = concat!(
    "A finished GOAT job's conformer ensemble, without coordinates (use job:<id>/goat:<member_index> ",
    "in get_geometry): energy_eh, delta_e_kcal_mol against member 0, boltzmann_weight_electronic at ",
    "298.15 K over the whole ensemble (electronic energy, not a free-energy population), converged, ",
    "ORCA's degeneracy_count, and the method level. Each call checks the energies' unit against ",
    "output.out and is refused if the check fails or cannot run. Pages of at most 200, next_offset. ",
    recovery_sentence!()
);

const GET_PROFILE: &str = concat!(
    "Reaction profile of parsed jobs. points (2-40, ordered): {label, kind min|ts, members (1-8): {job_id, ",
    "role solute|solvent, count 1-4}}; zero: a label (default first); solvent_concentration_m [S] (mol/L), ",
    "required iff a member is a solvent. Per point: dg_1atm_kcal (ORCA), corr_1m_kcal = dn*RT ln V_m, ",
    "corr_solv_kcal = dn_solv*RT ln [S], dg_kcal; linear span. Members: converged Opt/OptTS+Freq, one ",
    "method, ORCA 6.1.0/6.1.1 default thermochemistry (298.15 K, 1 atm), balancing the zero (atoms, charge). ",
    "Else a result: refused request|profile (null if served), profile null, every refusal listed in refusals ",
    "[{point_indices, job_ids, problem}]. ",
    recovery_sentence!()
);

// ----- arguments -----

/// No arguments; an unknown one is refused.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct NoArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct ListJobsArgs {
    /// Only jobs in this status: draft, queued, running, cancelling, completed, parsed, failed,
    /// cancelled or lost.
    #[schemars(length(max = 16))]
    pub status: Option<String>,
    /// Only jobs of this origin: user or mcp.
    #[schemars(length(max = 8))]
    pub origin: Option<String>,
    /// Only jobs in this group (an id from list_groups).
    #[schemars(length(max = 200))]
    pub group_id: Option<String>,
    /// Rows to skip (default 0): the previous page's next_offset.
    pub offset: Option<u64>,
    /// Rows in this page (default 20, at most 40).
    #[schemars(range(min = 1, max = 40))]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct JobIdArgs {
    /// The job's id (from list_jobs).
    #[schemars(length(max = 200))]
    pub job_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct GeometryArgs {
    /// job:<id>, job:<id>/scan:<k>, job:<id>/neb:<k|ts>, job:<id>/goat:<k> or molecule:<id>.
    #[schemars(length(max = 200))]
    pub source: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct MeasureArgs {
    /// As in get_geometry.
    #[schemars(length(max = 200))]
    pub source: String,
    /// 2, 3 or 4 atom indices, 0-based: a distance, an angle (the middle one the vertex) or a
    /// dihedral.
    #[schemars(length(min = 2, max = 4))]
    pub atom_indices: Vec<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct ReadOutputArgs {
    /// The job's id (from list_jobs).
    #[schemars(length(max = 200))]
    pub job_id: String,
    /// Tail only: how many last lines (default 100, at most 400).
    #[schemars(range(min = 1, max = 400))]
    pub lines: Option<usize>,
    /// Search for this text; omit it for the tail. At most 200 characters.
    #[schemars(length(min = 1, max = 200))]
    pub query: Option<String>,
    /// Search only: treat query as a regular expression (default false: a literal substring).
    pub regex: Option<bool>,
    /// Search only: match case (default false).
    pub case_sensitive: Option<bool>,
    /// Search only: context lines on each side of a match (default 0, at most 3).
    #[schemars(range(max = 3))]
    pub context_lines: Option<usize>,
    /// Search only: matches to skip (default 0): the previous page's next_offset.
    pub offset: Option<usize>,
    /// Search only: matches in this page (default 20, at most 50).
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct SearchManualArgs {
    /// Words to search for (SQLite FTS5); at most 500 characters.
    #[schemars(length(max = 500))]
    pub query: String,
    /// Hits to return (default 10, at most 20).
    #[schemars(range(min = 1, max = 20))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct MemoryEstimateArgs {
    /// The input header: the ! lines and % blocks, without coordinates and without %maxcore. At
    /// most 20,000 characters.
    #[schemars(length(max = 20000))]
    pub header: String,
    /// "local" or a server profile id (from list_run_targets).
    #[schemars(length(max = 200))]
    pub target: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct ListGroupsArgs {
    /// Only groups whose name contains this (ASCII case-insensitive). At most 200 characters.
    #[schemars(length(max = 200))]
    pub name_contains: Option<String>,
    /// Only groups with exactly this name. At most 200 characters.
    #[schemars(length(max = 200))]
    pub name_equals: Option<String>,
    /// Only the groups of this project (a top-level group's id, from project_id).
    #[schemars(length(min = 1, max = 64))]
    pub project: Option<String>,
    /// Only groups whose path matches these words in order (see the description). At most 200
    /// characters.
    #[schemars(length(max = 200))]
    pub path_contains: Option<String>,
    /// Groups to skip (default 0): the previous page's next_offset.
    pub offset: Option<usize>,
    /// Groups in this page (default 50, at most 50; a larger value is clamped).
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct CompareGeometryArgs {
    /// The first geometry: as in get_geometry.
    #[schemars(length(max = 200))]
    pub a: String,
    /// The second geometry, superposed on a.
    #[schemars(length(max = 200))]
    pub b: String,
    /// 0-based atom indices present in both, with the same elements (at most 600); all atoms if absent.
    #[schemars(length(min = 1, max = 600))]
    pub atoms: Option<Vec<usize>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct CompareToArgs {
    /// job:<id> of the other job.
    #[schemars(length(max = 200))]
    pub source: String,
    /// The other job's mode index (trans/rot zero modes counted).
    pub mode_index: usize,
    /// 0-based atom indices present in both jobs, with the same elements (at most 600); all if absent.
    #[schemars(length(min = 1, max = 600))]
    pub atoms: Option<Vec<usize>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct GetModeArgs {
    /// job:<id> of a job with a frequency calculation.
    #[schemars(length(max = 200))]
    pub source: String,
    /// The mode's index in the frequency list, trans/rot zero modes counted.
    pub mode_index: usize,
    /// Groups of 0-based atom indices (at most 20; they may overlap): each group's share.
    #[schemars(length(max = 20))]
    pub groups: Option<Vec<Vec<usize>>>,
    /// Include the Cartesian displacement per atom (default false).
    pub include_vector: Option<bool>,
    /// Another job's mode to compare with (mass-weighted |cos| after superposition).
    pub compare_to: Option<CompareToArgs>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct ListMoleculesArgs {
    /// Only molecules whose name contains this (ASCII case-insensitive). At most 200 characters.
    #[schemars(length(max = 200))]
    pub name_contains: Option<String>,
    /// Molecules to skip (default 0): the previous page's next_offset.
    pub offset: Option<usize>,
    /// Molecules in this page (default 50, at most 80).
    #[schemars(range(min = 1, max = 80))]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct GoatEnsembleArgs {
    /// The GOAT job's id (from list_jobs).
    #[schemars(length(max = 200))]
    pub job_id: String,
    /// Members to skip (default 0): the previous page's next_offset.
    pub offset: Option<usize>,
    /// Members in this page (default and at most 200).
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<u32>,
}

/// A profile point's kind (ADR-032 §1).
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(crate = "rmcp::schemars")]
pub enum ProfileKindArg {
    /// An intermediate.
    Min,
    /// A transition state.
    Ts,
}

/// A profile member's role (ADR-032 §1).
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(crate = "rmcp::schemars")]
pub enum ProfileRoleArg {
    /// A solute.
    Solute,
    /// An explicit solvent molecule (its release earns RT ln [S]).
    Solvent,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct ProfileMemberArgs {
    /// A parsed job's id (from list_jobs).
    #[schemars(length(max = 200))]
    pub job_id: String,
    pub role: ProfileRoleArg,
    /// Equivalents of this job in the point (default 1, at most 4).
    #[schemars(range(min = 1, max = 4))]
    pub count: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct ProfilePointArgs {
    /// A unique label, 1 to 80 characters.
    #[schemars(length(min = 1, max = 80))]
    pub label: String,
    pub kind: ProfileKindArg,
    /// 1 to 8 members; a job at most once per point (use count).
    #[schemars(length(min = 1, max = 8))]
    pub members: Vec<ProfileMemberArgs>,
}

/// `get_profile`'s arguments: the core's [`crate::profile::ProfileRequest`] with a schema and
/// `deny_unknown_fields` (the core carries no MCP types, ADR-032 §7).
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct ProfileArgs {
    /// The points in reaction-coordinate order, 2 to 40.
    #[schemars(length(min = 2, max = 40))]
    pub points: Vec<ProfilePointArgs>,
    /// The reference point's label (default: the first point).
    #[schemars(length(min = 1, max = 80))]
    pub zero: Option<String>,
    /// [S] in mol/L, in (0, 60]: required when any member is a solvent, refused otherwise.
    #[schemars(range(min = 0.0, max = 60.0))]
    pub solvent_concentration_m: Option<f64>,
}

impl ProfileArgs {
    /// The core's request (`count` defaults to 1, as the core's own deserialisation does).
    pub fn into_request(self) -> crate::profile::ProfileRequest {
        use crate::profile::{MemberSpec, PointKind, PointSpec, ProfileRequest, Role};
        let points = self
            .points
            .into_iter()
            .map(|p| PointSpec {
                label: p.label,
                kind: match p.kind {
                    ProfileKindArg::Min => PointKind::Min,
                    ProfileKindArg::Ts => PointKind::Ts,
                },
                members: p
                    .members
                    .into_iter()
                    .map(|m| MemberSpec {
                        job_id: m.job_id,
                        role: match m.role {
                            ProfileRoleArg::Solute => Role::Solute,
                            ProfileRoleArg::Solvent => Role::Solvent,
                        },
                        count: m.count.unwrap_or(1),
                    })
                    .collect(),
            })
            .collect();
        ProfileRequest { points, zero: self.zero, solvent_concentration_m: self.solvent_concentration_m }
    }
}

/// `read_output`'s request: the tail without `query`, a search with it. A search-only argument with
/// no `query`, or `lines` with one, is refused rather than ignored.
pub fn output_request(a: &ReadOutputArgs) -> Result<OutputRequest, ToolError> {
    match &a.query {
        None => {
            let search_only = [
                ("regex", a.regex.is_some()),
                ("case_sensitive", a.case_sensitive.is_some()),
                ("context_lines", a.context_lines.is_some()),
                ("offset", a.offset.is_some()),
                ("limit", a.limit.is_some()),
            ];
            let given: Vec<&str> = search_only.iter().filter(|(_, set)| *set).map(|(name, _)| *name).collect();
            if !given.is_empty() {
                return Err(ToolError::refused(format!("{} apply to a search only; give query, or leave them out for the tail", given.join(", "))));
            }
            Ok(OutputRequest::Tail { lines: a.lines })
        }
        Some(query) => {
            if a.lines.is_some() {
                return Err(ToolError::refused("lines applies to the tail only; leave it out of a search, or leave out query"));
            }
            Ok(OutputRequest::Search {
                query: query.clone(),
                regex: a.regex.unwrap_or(false),
                case_sensitive: a.case_sensitive.unwrap_or(false),
                context_lines: a.context_lines,
                offset: a.offset,
                limit: a.limit,
            })
        }
    }
}

// ----- the mapping -----

/// A core's answer as the client receives it: the value as compact JSON, or a tool error. See the
/// module docs.
pub fn respond<T: Serialize>(tool: &str, answer: Result<T, ToolError>) -> CallToolResult {
    match answer.and_then(|value| served_text(&value)) {
        Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(error_text(tool, &e))]),
    }
}

/// The value's compact JSON, checked against [`RESULT_CAP_BYTES`] as it is served: the cores check
/// it too, and this is the post-condition at the boundary the client sees.
pub fn served_text<T: Serialize>(value: &T) -> Result<String, ToolError> {
    let text = result_text(value)?;
    let bytes = size_of_text(&text);
    if bytes > RESULT_CAP_BYTES {
        return Err(ToolError::TooLarge { bytes, cap: RESULT_CAP_BYTES });
    }
    Ok(text)
}

/// A tool error's text: the error's own message (an app fault named as one), cut to
/// [`REFUSAL_MAX_BYTES`].
pub fn error_text(tool: &str, e: &ToolError) -> String {
    let text = match e {
        ToolError::App(app) => format!("{tool} failed: {app}"),
        other => other.to_string(),
    };
    clip(&text, REFUSAL_MAX_BYTES).0
}

// ----- threads and the lock -----

/// Run `work` on Tauri's blocking pool, never on an async worker, and wait for it.
pub async fn on_blocking_pool<T: Send + 'static>(work: impl FnOnce() -> Result<T, ToolError> + Send + 'static) -> Result<T, ToolError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| ToolError::App(AppError::Internal(format!("the tool's task failed: {e}"))))?
}

fn lock(db: &DbState) -> Result<std::sync::MutexGuard<'_, Connection>, ToolError> {
    db.lock().map_err(ToolError::App)
}

impl McpService {
    /// `read` with `DbState` locked once, on the blocking pool. The guard drops when `read` returns,
    /// inside the blocking task: never held across an `.await`.
    pub(super) async fn with_db<T: Send + 'static>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, ToolError> + Send + 'static,
    ) -> Result<T, ToolError> {
        let db = self.db.clone();
        on_blocking_pool(move || read(&*lock(db.db())?)).await
    }

    /// `read_output`: the output path under the lock, then the bounded file read after it is
    /// released.
    async fn output(&self, a: ReadOutputArgs) -> Result<crate::mcp::tools::output::OutputView, ToolError> {
        let request = output_request(&a)?;
        let db = self.db.clone();
        on_blocking_pool(move || {
            let path = {
                let conn = lock(db.db())?;
                output_path(&conn, &a.job_id)?
            };
            read_output_at(&a.job_id, path.as_deref().map_err(String::as_str), &request)
        })
        .await
    }

    /// `get_mode`: the jobs' stored results under the lock, then each compared job's `.hess` masses
    /// after it is released. A job outside the measured `.hess` frame is refused before its `.hess`
    /// is read.
    async fn mode(&self, a: GetModeArgs) -> Result<GetModeView, ToolError> {
        let db = self.db.clone();
        on_blocking_pool(move || {
            let (first, second) = {
                let conn = lock(db.db())?;
                let first = mode_job_conn(&conn, &a.source)?;
                let second = a.compare_to.as_ref().map(|c| mode_job_conn(&conn, &c.source)).transpose()?;
                (first, second)
            };
            let compare = a.compare_to.map(|c| CompareTo { source: c.source, mode_index: c.mode_index, atoms: c.atoms });
            let read = |job: crate::mcp::tools::mode::ModeJob| -> Result<ReadModeJob, ToolError> {
                if let Some(why) = outside_hess_frame(&job.input) {
                    return Err(ToolError::refused(format!("{}: {why}; compare_to is refused", crate::mcp::tools::echo(&job.source))));
                }
                let masses = hess_masses(&job)?;
                Ok(ReadModeJob { job, masses })
            };
            let (first, second) = match second {
                None => (ReadModeJob { job: first, masses: None }, None),
                Some(second) => (read(first)?, Some(read(second)?)),
            };
            get_mode_of(&first, a.mode_index, a.groups.as_deref(), a.include_vector.unwrap_or(false), second.as_ref().zip(compare.as_ref()))
        })
        .await
    }

    /// `get_goat_ensemble`: the job row under the lock, the ensemble and `output.out` after it.
    async fn goat(&self, a: GoatEnsembleArgs) -> Result<GoatEnsembleView, ToolError> {
        let db = self.db.clone();
        on_blocking_pool(move || {
            let (dir, input) = {
                let conn = lock(db.db())?;
                goat_job_conn(&conn, &a.job_id)?
            };
            goat_ensemble_at(&a.job_id, &dir, &input, a.offset, a.limit)
        })
        .await
    }

    /// `get_profile`: every member's row in one statement under one hold of the lock, then each
    /// member's bounded `output.out` head and tail after it is released (ADR-032 §5).
    async fn profile(&self, a: ProfileArgs) -> Result<ProfileAnswer, ToolError> {
        let request = a.into_request();
        let db = self.db.clone();
        on_blocking_pool(move || get_profile_with(db.db(), &request, &|| {})).await
    }

    /// `memory_estimate`: no lock here; the core locks `DbState` itself.
    async fn estimate(&self, a: MemoryEstimateArgs) -> Result<crate::mcp::tools::memory::MemoryEstimateView, ToolError> {
        let (db, host) = (self.db.clone(), self.host.clone());
        on_blocking_pool(move || memory_estimate(db.db(), &host.meminfo, &host.data_dir, &a.header, &a.target)).await
    }
}

// ----- the tools -----

#[tool_router(router = read_tools_router, vis = "pub(super)")]
impl McpService {
    #[tool(description = LIST_JOBS)]
    async fn list_jobs(&self, Parameters(a): Parameters<ListJobsArgs>) -> Result<CallToolResult, ErrorData> {
        let filter = JobFilter { status: a.status, origin: a.origin, group_id: a.group_id };
        let (offset, limit) = (a.offset, a.limit);
        Ok(respond("list_jobs", self.with_db(move |c| list_jobs(c, &filter, offset, limit)).await))
    }

    #[tool(description = GET_JOB)]
    async fn get_job(&self, Parameters(a): Parameters<JobIdArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("get_job", self.with_db(move |c| get_job(c, &a.job_id)).await))
    }

    #[tool(description = GET_RESULTS)]
    async fn get_results(&self, Parameters(a): Parameters<JobIdArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("get_results", self.with_db(move |c| get_results(c, &a.job_id)).await))
    }

    #[tool(description = GET_GEOMETRY)]
    async fn get_geometry(&self, Parameters(a): Parameters<GeometryArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("get_geometry", self.with_db(move |c| get_geometry(c, &a.source)).await))
    }

    #[tool(description = MEASURE)]
    async fn measure(&self, Parameters(a): Parameters<MeasureArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("measure", self.with_db(move |c| measure(c, &a.source, &a.atom_indices)).await))
    }

    #[tool(description = READ_OUTPUT)]
    async fn read_output(&self, Parameters(a): Parameters<ReadOutputArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("read_output", self.output(a).await))
    }

    #[tool(description = SEARCH_MANUAL)]
    async fn search_manual(&self, Parameters(a): Parameters<SearchManualArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("search_manual", self.with_db(move |c| search_manual(c, &a.query, a.limit)).await))
    }

    #[tool(description = LIST_RUN_TARGETS)]
    async fn list_run_targets(&self, Parameters(_): Parameters<NoArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("list_run_targets", self.with_db(list_run_targets).await))
    }

    #[tool(description = MEMORY_ESTIMATE)]
    async fn memory_estimate(&self, Parameters(a): Parameters<MemoryEstimateArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("memory_estimate", self.estimate(a).await))
    }

    #[tool(description = LIST_GROUPS)]
    async fn list_groups(&self, Parameters(a): Parameters<ListGroupsArgs>) -> Result<CallToolResult, ErrorData> {
        let read = move |c: &Connection| {
            let query = GroupsQuery {
                name_contains: a.name_contains.as_deref(),
                name_equals: a.name_equals.as_deref(),
                project: a.project.as_deref(),
                path_contains: a.path_contains.as_deref(),
                offset: a.offset,
                limit: a.limit,
            };
            list_groups(c, &query)
        };
        Ok(respond("list_groups", self.with_db(read).await))
    }

    #[tool(description = COMPARE_GEOMETRY)]
    async fn compare_geometry(&self, Parameters(a): Parameters<CompareGeometryArgs>) -> Result<CallToolResult, ErrorData> {
        let read = move |c: &Connection| compare_geometry(c, &a.a, &a.b, a.atoms.as_deref());
        Ok(respond("compare_geometry", self.with_db(read).await))
    }

    #[tool(description = GET_MODE)]
    async fn get_mode(&self, Parameters(a): Parameters<GetModeArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("get_mode", self.mode(a).await))
    }

    #[tool(description = LIST_MOLECULES)]
    async fn list_molecules(&self, Parameters(a): Parameters<ListMoleculesArgs>) -> Result<CallToolResult, ErrorData> {
        let read = move |c: &Connection| list_molecules(c, a.name_contains.as_deref(), a.offset, a.limit);
        Ok(respond("list_molecules", self.with_db(read).await))
    }

    #[tool(description = GET_GOAT_ENSEMBLE)]
    async fn get_goat_ensemble(&self, Parameters(a): Parameters<GoatEnsembleArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("get_goat_ensemble", self.goat(a).await))
    }

    #[tool(description = GET_PROFILE)]
    async fn get_profile(&self, Parameters(a): Parameters<ProfileArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(respond("get_profile", self.profile(a).await))
    }
}
