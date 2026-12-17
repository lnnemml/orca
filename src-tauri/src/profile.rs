//! The profile table's pure core (ADR-032, unit B11 Part A): relative free energies of a declared
//! reaction profile, with the standard-state corrections applied term by term and the linear energetic
//! span. **No database, no files, no MCP server types**: Part B reads each member's row and its bounded
//! `output.out` head and tail into a [`MemberFacts`], and calls [`compute_profile`].
//!
//! **A number is right or refused (rule #9).** Every member condition of ADR-032 §2 is a positive
//! check — a member is admitted only when each fact is positively established, never because a
//! denylist missed it — and every refusal is gathered **before any number is computed**:
//!
//! - optimised and stationary: `status = parsed`, a `!` keyword of [`OPT_FAMILY`] and one of
//!   [`FREQ_TYPE`], `converged = Some(true)`, `earlier_not_converged = Some(false)`, every `%geom`
//!   block through the fail-closed allowlist `geom_leaves_a_stationary_point`;
//! - the same method: the header read by `header_of_input`, the level by the strict
//!   `MethodSignature::of_level_text` (the `level_from_job_conn` path), identical for every member;
//! - the default thermochemistry: no `%freq` block, only [`ALLOWED_BLOCKS`], no `!` token beginning
//!   with `mass`, `scale_factor` absent or exactly 1.0, `|T − 298.15| ≤ 1e-6`;
//! - plain atoms: every coordinate row's element token is itself an element (`z_of`), and the input's
//!   element sequence equals the stored final geometry's, in order;
//! - a measured ORCA version ([`MEASURED_ORCA_VERSIONS`]) by the first `Program Version` in the head;
//! - the printed thermochemistry: the **last** `THERMOCHEMISTRY AT` section of the tail prints the
//!   measured defaults (`wiki/orca/thermochemistry.md` §a), and its `Final Gibbs free energy` is the
//!   stored G within [`PRINTED_G_TOL_EH`];
//! - a readable charge (`locate_charge_mult`, strict);
//!
//! then, per point against the zero, the atom balance (`Σ count · elements`) and the charge balance
//! (`Σ count · charge`), one Hill formula for every solvent member, and one role per job.
//!
//! **Units (rule #11).** G arrives in Eh (`free_energy_g_eh`), T in K; differences are converted to
//! kcal/mol once, by [`HARTREE_TO_KCAL_MOL`]. `V_m = R·T / 1 atm` in L/mol (R in J/(mol·K), 1 atm =
//! 101,325 Pa — ORCA's pressure unit, measured in `thermochemistry.md` §b).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::connection_test::parse_orca_version;
use crate::mcp::assemble::read_coordinate_block;
use crate::mcp::charge_mult::locate_charge_mult;
use crate::mcp::classify::{normalise_element, FREQ_TYPE, OPT_FAMILY};
use crate::mcp::header::{parse_header, ParsedHeader};
use crate::mcp::resolve::{geom_leaves_a_stationary_point, header_of_input, ident};
use crate::mcp::signature::{has_keyword, MethodSignature};
use crate::mcp::tools::clip;
use crate::mcp::tools::goat::GAS_CONSTANT_KCAL_MOL_K;
use crate::mcp::tools::molecules::hill_formula;
use crate::models::job::JobStatus;
use crate::parse::elements::z_of;
use crate::parse::units::HARTREE_TO_KCAL_MOL;

/// Points per profile: at least, at most (ADR-032 §1).
pub const MIN_POINTS: usize = 2;
pub const MAX_POINTS: usize = 40;
/// Members per point, at most (at least one).
pub const MAX_MEMBERS: usize = 8;
/// A member's `count`: at most (at least one; the default).
pub const MAX_COUNT: u32 = 4;
/// A point label: 1 to this many characters.
pub const LABEL_MAX_CHARS: usize = 80;
/// `solvent_concentration_m` must lie in (0, this], mol/L.
pub const MAX_SOLVENT_CONCENTRATION_M: f64 = 60.0;

/// The temperature every member must have, K: ORCA's default (measured, `thermochemistry.md` §a).
pub const STANDARD_TEMPERATURE_K: f64 = 298.15;
/// `|temperature_k − 298.15|` at most, K.
pub const TEMPERATURE_TOL_K: f64 = 1e-6;
/// R in J/(mol·K) (CODATA), for `V_m`. Pinned equal to `GAS_CONSTANT_KCAL_MOL_K · 4184` by a test.
pub const GAS_CONSTANT_J_MOL_K: f64 = 8.314462618;
/// 1 atm in Pa: ORCA's `Pressure ... 1.00 atm` (measured against Sackur–Tetrode, `thermochemistry.md` §b).
pub const STANDARD_PRESSURE_PA: f64 = 101_325.0;
/// L per m³.
pub const LITRES_PER_CUBIC_METRE: f64 = 1000.0;
/// Two δ (or two minima) within this many kcal/mol are a tie; every tied point is listed.
pub const TIE_KCAL_MOL: f64 = 0.005;

/// The ORCA versions whose default thermochemistry is measured: 6.1.1 by run, 6.1.0 by the
/// cross-version fixture `tests/fixtures/xver/opt_freq_water` (identical `$THERMOCHEMISTRY` blocks).
pub const MEASURED_ORCA_VERSIONS: [&str; 2] = ["6.1.1", "6.1.0"];
/// The only `%` blocks a member's header may hold (ADR-032 §2.3). The app's own `%maxcore <n>`
/// directive never reaches the header as a block: `header_of_input` sets it aside first (pinned by
/// `tests::header_lexer_sets_maxcore_aside_and_keeps_pal_a_block`); `maxcore` is listed as the ADR names it.
pub const ALLOWED_BLOCKS: [&str; 5] = ["pal", "maxcore", "scf", "cpcm", "geom"];
/// Part B reads at most this many bytes from the start of `output.out` (the banner is at ~3.7 KB).
pub const OUTPUT_HEAD_MAX_BYTES: u64 = 64 * 1024;
/// Part B reads at most this many bytes from the end of `output.out`.
pub const OUTPUT_TAIL_MAX_BYTES: u64 = 256 * 1024;

/// The basis every number of a profile rests on (ADR-032 §4).
pub const BASIS_SENTENCE: &str = "ORCA 6.1.x default thermochemistry — quasi-RRHO, reference 100 cm⁻¹, cut-off 1 cm⁻¹, \
298.15 K, 1 atm, the rotational symmetry number as ORCA determined it — measured in wiki/orca/thermochemistry.md; \
standard-state corrections applied as declared; isotopic masses not checked";
/// What the span is (ADR-032 §3, F4).
pub const SPAN_DEFINITION: &str =
    "linear: highest TS minus the deepest preceding intermediate; no cyclic ΔG_r term";

// ---------------------------------------------------------------------------------------------
// Input (ADR-032 §1)
// ---------------------------------------------------------------------------------------------

/// A point's kind: an intermediate (`min`) or a transition state (`ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PointKind {
    Min,
    Ts,
}

/// A member's role: a solute, or an explicit solvent molecule (whose release earns `RT ln [S]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Solute,
    Solvent,
}

fn default_count() -> u32 {
    1
}

/// One member of a point: a job, its role, and how many equivalents of it the point holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberSpec {
    pub job_id: String,
    pub role: Role,
    #[serde(default = "default_count")]
    pub count: u32,
}

/// One point of the profile, in reaction-coordinate order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointSpec {
    pub label: String,
    pub kind: PointKind,
    pub members: Vec<MemberSpec>,
}

/// The caller's declaration (`get_profile`'s arguments, ADR-032 §1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileRequest {
    pub points: Vec<PointSpec>,
    /// The reference point's label; the first point when absent.
    #[serde(default)]
    pub zero: Option<String>,
    /// [S] in mol/L: required iff any member is a solvent.
    #[serde(default)]
    pub solvent_concentration_m: Option<f64>,
}

/// Why the declaration itself is malformed. Checked before any member is looked at.
///
/// A problem names **where** it was found by the point's 0-based index (`index`; `first` for the
/// earlier point a repeat collides with) and the job, if any, by its id as a field — never inside
/// its text. Its Display is the **reason alone**: it quotes no label, no zero and no job id (ADR-032
/// Part B amendment), so a caller's string is never echoed through it, and a request holding a
/// thousand copies of one label yields a thousand entries of at most two indices each, not one entry
/// listing them all. A member position (`member`) has no field of its own in a refusal entry, so it
/// is named in the text.
#[derive(Debug, Clone, PartialEq, Error, Serialize)]
pub enum InputProblem {
    #[error("{0} points; a profile has {MIN_POINTS} to {MAX_POINTS}")]
    PointCount(usize),
    #[error("a label is 1 to {LABEL_MAX_CHARS} characters")]
    LabelLength { index: usize },
    /// `index` repeats the label of `first`, the earlier point.
    #[error("the label repeats an earlier point's; labels are unique")]
    DuplicateLabel { index: usize, first: usize },
    #[error("{count} members; a point has 1 to {MAX_MEMBERS}")]
    MemberCount { index: usize, count: usize },
    /// A job id that is not an id (`mcp::resolve::ident`). The id is not carried: `ident`'s own
    /// message quotes it.
    #[error("member {member}: a job id is printable ASCII with no space and no `/`")]
    JobId { index: usize, member: usize },
    #[error("count {count}; a count is 1 to {MAX_COUNT}")]
    Count { index: usize, job_id: String, count: u32 },
    #[error("the point lists a job twice; use `count` for equivalents")]
    JobTwiceInPoint { index: usize, job_id: String },
    /// `index` is the point where the job's second role was found.
    #[error("a job that is a solute in one point and a solvent in another; a job has one role everywhere")]
    JobTwoRoles { index: usize, job_id: String },
    #[error("the zero is not a point label")]
    UnknownZero,
    #[error("a member is a solvent, so solvent_concentration_m is required")]
    ConcentrationMissing,
    #[error("solvent_concentration_m is given but no member is a solvent")]
    ConcentrationUnused,
    #[error("solvent_concentration_m {0} is outside (0, {MAX_SOLVENT_CONCENTRATION_M}] mol/L")]
    ConcentrationRange(f64),
}

impl InputProblem {
    /// The 0-based points where the problem was found: the point itself, and for a repeated label the
    /// earlier point second. At most two, whatever the request holds.
    pub fn point_indices(&self) -> Vec<usize> {
        match self {
            InputProblem::DuplicateLabel { index, first } => vec![*index, *first],
            InputProblem::LabelLength { index }
            | InputProblem::MemberCount { index, .. }
            | InputProblem::JobId { index, .. }
            | InputProblem::Count { index, .. }
            | InputProblem::JobTwiceInPoint { index, .. }
            | InputProblem::JobTwoRoles { index, .. } => vec![*index],
            InputProblem::PointCount(_)
            | InputProblem::UnknownZero
            | InputProblem::ConcentrationMissing
            | InputProblem::ConcentrationUnused
            | InputProblem::ConcentrationRange(_) => Vec::new(),
        }
    }

    /// The job id the problem carries: `Count`, `JobTwiceInPoint` and `JobTwoRoles` hold the caller's
    /// id as given — which need not be an id (`ident` is a separate check) — and `get_profile` serves it
    /// in `job_ids` through `echo` (≤ 200 serialised bytes). `JobId` carries none (`ident`'s message
    /// quotes it), and an over-long id (> 200 bytes) never reaches `validate`: `check_echo_bounds`
    /// refuses it first, by position, with no id.
    pub fn job_id(&self) -> Option<&str> {
        match self {
            InputProblem::Count { job_id, .. }
            | InputProblem::JobTwiceInPoint { job_id, .. }
            | InputProblem::JobTwoRoles { job_id, .. } => Some(job_id),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// A member's already-read facts (filled by Part B from the DB row and the bounded file reads)
// ---------------------------------------------------------------------------------------------

/// What Part B has read for one job: the `jobs` / `results` row (ADR-032 §2, `json_extract` paths in
/// the comments) and the bounded head and tail of its `output.out`. `None` = not read or absent.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MemberFacts {
    /// `jobs.title`, for the response only.
    pub title: Option<String>,
    /// `jobs.status`.
    pub status: Option<JobStatus>,
    /// `jobs.input_content`.
    pub input_content: String,
    /// `results.free_energy_g_eh`, Eh.
    pub free_energy_g_eh: Option<f64>,
    /// `results.imaginary_count`.
    pub imaginary_count: Option<u32>,
    /// `$.final_geometry.elements`.
    pub final_geometry_elements: Option<Vec<String>>,
    /// `$.converged`.
    pub converged: Option<bool>,
    /// `$.earlier_not_converged`.
    pub earlier_not_converged: Option<bool>,
    /// `$.frequencies.scale_factor`.
    pub scale_factor: Option<f64>,
    /// `$.thermochemistry.temperature_k`, K.
    pub temperature_k: Option<f64>,
    /// The first ≤ [`OUTPUT_HEAD_MAX_BYTES`] of `output.out`.
    pub output_head: Option<String>,
    /// The last ≤ [`OUTPUT_TAIL_MAX_BYTES`] of `output.out`.
    pub output_tail: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Refusals (ADR-032 §2): every one names the point(s) and the job — as fields, apart from its reason
// ---------------------------------------------------------------------------------------------

/// Why the printed thermochemistry of a member's `output.out` is not the measured default.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize)]
pub enum PrintedThermoProblem {
    #[error("no `THERMOCHEMISTRY AT` section in the last 256 KB")]
    NoSection,
    #[error("the last THERMOCHEMISTRY section is at `{0}`, not 298.15K")]
    SectionTemperature(String),
    #[error("the last THERMOCHEMISTRY section reaches no `Final Gibbs free energy` line")]
    NoEnd,
    #[error("the last THERMOCHEMISTRY section's header line `{0}` is not `<key> ... <value>`")]
    HeaderShape(String),
    #[error("the last THERMOCHEMISTRY section prints `{0}` twice")]
    DuplicateKey(String),
    #[error("the last THERMOCHEMISTRY section prints `{0}`, a header line with no run record")]
    UnknownKey(String),
    #[error("the last THERMOCHEMISTRY section prints `{key}` as {found:?}, not `{want}`")]
    Value { key: String, want: String, found: Option<String> },
    #[error("the last THERMOCHEMISTRY section prints the qRRHO reference frequency as {found:?}, not `100.0 cm-1`")]
    ReferenceFrequency { found: Vec<String> },
    #[error("the last THERMOCHEMISTRY section's `Final Gibbs free energy` line `{0}` is not `... <number> Eh`")]
    FinalGibbsUnreadable(String),
    /// The linear line on a member whose stored final geometry is not one atom (or was not read):
    /// only the monatomic case is measured, so a linear polyatomic stays UNDETERMINED (Anton).
    #[error("the last THERMOCHEMISTRY section prints `The molecule is recognized as being linear` for a member of {} atoms; that line is admitted only for a single atom", atoms_text(*.atoms))]
    LinearLineNotSingleAtom { atoms: Option<usize> },
}

/// An atom count as a refusal prints it: the number, or `an unknown number of` when none was read.
fn atoms_text(atoms: Option<usize>) -> String {
    atoms.map_or_else(|| "an unknown number of".to_string(), |n| n.to_string())
}

/// Why one member does not qualify. Each is a positive fact that could not be established.
#[derive(Debug, Clone, PartialEq, Error, Serialize)]
pub enum MemberProblem {
    #[error("no such job, or its row was not read")]
    UnknownJob,
    #[error("status {}, not `parsed`", .0.as_deref().unwrap_or("unknown"))]
    Status(Option<String>),
    #[error("the charge is unreadable: {0}")]
    Charge(String),
    #[error("the input's header does not separate from its coordinates: {0}")]
    Header(String),
    #[error("the method level does not read strictly: {0}")]
    Level(String),
    #[error("no optimisation keyword (Opt, OptTS, TightOpt, VeryTightOpt, LooseOpt): a profile takes optimised jobs only")]
    NotOptimisation,
    #[error("no frequency keyword (Freq, NumFreq, AnFreq)")]
    NoFrequencies,
    #[error("the optimisation is not known to have converged (converged = {0:?})")]
    NotConverged(Option<bool>),
    #[error("an earlier optimisation in the output is not known to have converged (earlier_not_converged = {0:?}; a re-parse sets it)")]
    EarlierNotConverged(Option<bool>),
    #[error("a %geom block holds more than Calc_Hess / Recalc_Hess / MaxIter (a constraint, OptimizeHydrogens, inhessname, a sub-block): not a free stationary point")]
    GeomNotStationary,
    #[error("a %freq block: any %freq key may change G, and no run shows one that does not")]
    FreqBlock,
    #[error("a %{0} block; a member's header may hold only %pal, %maxcore, %scf, %cpcm and %geom")]
    BlockNotAllowed(String),
    #[error("the keyword `{0}` changes the atomic masses")]
    MassKeyword(String),
    #[error("a frequency scale factor of {0}; the stored G must be unscaled (1.0)")]
    ScaleFactor(f64),
    #[error("no stored G")]
    MissingFreeEnergy,
    #[error("the stored temperature is {0:?} K, not 298.15 K")]
    Temperature(Option<f64>),
    #[error("no stored imaginary-mode count")]
    MissingImaginaryCount,
    #[error("no stored final geometry, or an element in it that is not a plain element")]
    Geometry,
    #[error("coordinate row {atom} (0-based) is not a plain element (a fragment tag, a ghost atom or a point charge)")]
    AtomToken { atom: usize },
    #[error("the head of output.out was not read")]
    NoOutputHead,
    #[error("the tail of output.out was not read")]
    NoOutputTail,
    #[error("output.out names no `Program Version x.y.z` in its first 64 KB")]
    NoVersion,
    #[error("ORCA {0}: the thermochemistry basis is measured for 6.1.0 / 6.1.1 only")]
    UnmeasuredVersion(String),
    #[error("{0}")]
    PrintedThermo(PrintedThermoProblem),
    #[error("the last THERMOCHEMISTRY section prints G = {printed} Eh, the stored G is {stored} Eh (|Δ| > 1e-8 Eh): the checked section is not the stored G's")]
    PrintedGibbsMismatch { printed: f64, stored: f64 },
    #[error("the input's coordinate block ({input_atoms} atoms) and the stored final geometry ({stored_atoms} atoms) differ first at atom {index} (0-based)")]
    ElementSequence { index: usize, input_atoms: usize, stored_atoms: usize },
}

/// One element's surplus in a point against the zero (negative = a deficit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ElementDelta {
    pub element: String,
    pub delta: i64,
}

/// Why the profile is refused. Gathered in full before any number is computed. The Display names
/// the points and jobs first and the reason last; `get_profile` serves [`Refusal::reason`] with the
/// identity apart ([`Refusal::point_labels`], [`Refusal::job_ids`]).
#[derive(Debug, Clone, PartialEq, Error, Serialize)]
pub enum Refusal {
    #[error("point(s) {}, job {job_id}: {problem}", quoted(points))]
    Member { points: Vec<String>, job_id: String, problem: MemberProblem },
    #[error("point `{point}`, job {job_id}: method `{signature}` differs from `{reference_signature}` (point `{reference_point}`, job {reference_job_id})")]
    MixedMethod {
        point: String,
        job_id: String,
        signature: String,
        reference_point: String,
        reference_job_id: String,
        reference_signature: String,
    },
    #[error("the solvent members have more than one formula ({}); one [S] serves one solvent", formulas.iter().map(|(j, f)| format!("job {j}: {f}")).collect::<Vec<_>>().join(", "))]
    SolventFormulas { formulas: Vec<(String, String)> },
    #[error("point `{point}` does not balance the zero `{zero}` in atoms: {}", deltas(difference))]
    AtomBalance { point: String, zero: String, difference: Vec<ElementDelta> },
    #[error("point `{point}` has total charge {charge}, the zero `{zero}` has {zero_charge}")]
    ChargeBalance { point: String, zero: String, charge: i64, zero_charge: i64 },
}

/// Each of `MixedMethod`'s two signatures is cut to this many serialised bytes in its reason, so
/// both survive a 600-byte cut of the whole reason (ADR-032 Part B amendment).
pub const SIGNATURE_MAX_BYTES: usize = 280;

impl Refusal {
    /// The points the refusal is about, by label (unique once `validate` passes), in the order a
    /// refusal entry lists them: a member's every point; `[point, reference point]`; `[point, zero]`;
    /// none for the solvent formulas.
    pub fn point_labels(&self) -> Vec<&str> {
        match self {
            Refusal::Member { points, .. } => points.iter().map(String::as_str).collect(),
            Refusal::MixedMethod { point, reference_point, .. } => vec![point, reference_point],
            Refusal::AtomBalance { point, zero, .. } | Refusal::ChargeBalance { point, zero, .. } => vec![point, zero],
            Refusal::SolventFormulas { .. } => Vec::new(),
        }
    }

    /// The jobs the refusal is about: a member's job; `[job, reference job]`; every solvent job; none
    /// for a balance.
    pub fn job_ids(&self) -> Vec<&str> {
        match self {
            Refusal::Member { job_id, .. } => vec![job_id],
            Refusal::MixedMethod { job_id, reference_job_id, .. } => vec![job_id, reference_job_id],
            Refusal::SolventFormulas { formulas } => formulas.iter().map(|(j, _)| j.as_str()).collect(),
            Refusal::AtomBalance { .. } | Refusal::ChargeBalance { .. } => Vec::new(),
        }
    }

    /// The reason alone: no label and no job id ([`Refusal::point_labels`] and [`Refusal::job_ids`]
    /// carry the identity). Unlike the Display, which leads with the labels, a cut of this text can
    /// only shorten the reason, never replace it with names.
    pub fn reason(&self) -> String {
        match self {
            Refusal::Member { problem, .. } => problem.to_string(),
            Refusal::MixedMethod { signature, reference_signature, .. } => format!(
                "method `{}` differs from the reference's `{}`",
                clip(signature, SIGNATURE_MAX_BYTES).0,
                clip(reference_signature, SIGNATURE_MAX_BYTES).0
            ),
            Refusal::SolventFormulas { formulas } => format!(
                "the solvent members have more than one formula (in job order: {}); one [S] serves one solvent",
                formulas.iter().map(|(_, f)| f.as_str()).collect::<Vec<_>>().join(", ")
            ),
            Refusal::AtomBalance { difference, .. } => {
                format!("the point does not balance the zero in atoms: {}", deltas(difference))
            }
            Refusal::ChargeBalance { charge, zero_charge, .. } => {
                format!("the point has total charge {charge}, the zero has {zero_charge}")
            }
        }
    }
}

fn quoted(points: &[String]) -> String {
    points.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ")
}

fn deltas(d: &[ElementDelta]) -> String {
    d.iter().map(|e| format!("{} {:+}", e.element, e.delta)).collect::<Vec<_>>().join(", ")
}

/// Why no profile is returned.
#[derive(Debug, Clone, PartialEq, Error, Serialize)]
pub enum ProfileError {
    #[error("the request is malformed: {}", join(.0))]
    Input(Vec<InputProblem>),
    #[error("the profile is refused: {}", join(.0))]
    Refused(Vec<Refusal>),
    /// A member that passed every refusal but whose facts are missing at the arithmetic: a bug in
    /// this module, never a number.
    #[error("internal: {0}")]
    Internal(String),
}

fn join<T: fmt::Display>(items: &[T]) -> String {
    items.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
}

// ---------------------------------------------------------------------------------------------
// Output (ADR-032 §4)
// ---------------------------------------------------------------------------------------------

/// One member's row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemberRow {
    pub job_id: String,
    pub title: Option<String>,
    pub role: Role,
    pub count: u32,
    pub g_eh: f64,
    pub imaginary_count: u32,
}

/// One point's row: ORCA's 1 atm ΔG, each correction term, and the corrected ΔG.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PointRow {
    pub label: String,
    pub kind: PointKind,
    pub members: Vec<MemberRow>,
    pub g_point_eh: f64,
    pub dg_1atm_kcal: f64,
    pub dn: i64,
    pub dn_solv: i64,
    pub corr_1m_kcal: f64,
    pub corr_solv_kcal: f64,
    pub dg_kcal: f64,
    pub imaginary_modes: u32,
    pub warnings: Vec<String>,
}

/// The constants a profile used, stated once.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileConstants {
    pub temperature_k: f64,
    pub gas_constant_kcal_mol_k: f64,
    pub gas_constant_j_mol_k: f64,
    pub standard_pressure_pa: f64,
    pub hartree_to_kcal_mol: f64,
    pub molar_volume_l_mol: f64,
    pub rt_kcal: f64,
    pub rt_ln_vm_kcal: f64,
    pub solvent_concentration_m: Option<f64>,
    pub rt_ln_s_kcal: Option<f64>,
}

/// A TS's δ against its deepest preceding intermediate, or why it has none.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TsDelta {
    pub label: String,
    pub delta_kcal: Option<f64>,
    /// The deepest preceding `min` point (the first, on a tie).
    pub tdi: Option<String>,
    /// Other preceding `min` points within [`TIE_KCAL_MOL`] of it.
    pub tied_tdi: Vec<String>,
    pub reason: Option<String>,
}

/// The span's value and the points that determine it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpanValue {
    pub span_kcal: f64,
    pub tdts: String,
    pub tdi: String,
    pub tied_tdts: Vec<String>,
    pub tied_tdi: Vec<String>,
}

/// The linear span over the corrected ΔG (ADR-032 §3, F4).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpanResult {
    pub span: Option<SpanValue>,
    pub reason: Option<String>,
    pub per_ts: Vec<TsDelta>,
    pub definition: &'static str,
}

/// The whole result.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Profile {
    pub zero: String,
    pub method_signature: String,
    pub constants: ProfileConstants,
    pub basis: &'static str,
    pub points: Vec<PointRow>,
    pub span: SpanResult,
}

// ---------------------------------------------------------------------------------------------
// Arithmetic (ADR-032 §3)
// ---------------------------------------------------------------------------------------------

/// The molar volume of an ideal gas at `temperature_k` and 1 atm, L/mol: `R·T / 101325 Pa · 1000`.
pub fn molar_volume_l_mol(temperature_k: f64) -> f64 {
    GAS_CONSTANT_J_MOL_K * temperature_k / STANDARD_PRESSURE_PA * LITRES_PER_CUBIC_METRE
}

/// `RT` in kcal/mol.
pub fn rt_kcal(temperature_k: f64) -> f64 {
    GAS_CONSTANT_KCAL_MOL_K * temperature_k
}

/// `RT ln(V_m / 1 L mol⁻¹)`, kcal/mol: the 1 atm → 1 M correction per free species.
pub fn rt_ln_vm_kcal(temperature_k: f64) -> f64 {
    rt_kcal(temperature_k) * molar_volume_l_mol(temperature_k).ln()
}

/// `RT ln([S] / 1 M)`, kcal/mol: the 1 M → neat-solvent correction per released solvent molecule.
pub fn rt_ln_s_kcal(temperature_k: f64, concentration_m: f64) -> f64 {
    rt_kcal(temperature_k) * concentration_m.ln()
}

/// A point as the span sees it.
#[derive(Debug, Clone, Copy)]
pub struct SpanPoint<'a> {
    pub label: &'a str,
    pub kind: PointKind,
    pub dg_kcal: f64,
}

/// The linear energetic span: for each `ts` point j, `δ_j = ΔG(j) − min{ΔG(i) : i < j, kind(i) = min}`
/// (`None` with a reason when no `min` precedes it); the span is the largest δ. Ties (`|a − b| ≤
/// TIE_KCAL_MOL`) are listed for the TDTS and for the TDI.
pub fn linear_span(points: &[SpanPoint]) -> SpanResult {
    let mut per_ts = Vec::new();
    for (j, p) in points.iter().enumerate() {
        if p.kind != PointKind::Ts {
            continue;
        }
        let preceding: Vec<&SpanPoint> = points[..j].iter().filter(|q| q.kind == PointKind::Min).collect();
        let deepest = preceding.iter().copied().reduce(|a, b| if b.dg_kcal < a.dg_kcal { b } else { a });
        per_ts.push(match deepest {
            None => TsDelta {
                label: p.label.to_string(),
                delta_kcal: None,
                tdi: None,
                tied_tdi: Vec::new(),
                reason: Some("no min point precedes this TS".into()),
            },
            Some(m) => TsDelta {
                label: p.label.to_string(),
                delta_kcal: Some(p.dg_kcal - m.dg_kcal),
                tdi: Some(m.label.to_string()),
                tied_tdi: preceding
                    .iter()
                    .filter(|q| q.label != m.label && (q.dg_kcal - m.dg_kcal).abs() <= TIE_KCAL_MOL)
                    .map(|q| q.label.to_string())
                    .collect(),
                reason: None,
            },
        });
    }
    let best = per_ts
        .iter()
        .filter_map(|t| t.delta_kcal.map(|d| (t, d)))
        .reduce(|a, b| if b.1 > a.1 { b } else { a });
    let (span, reason) = match best {
        Some((t, d)) => {
            let tied_tdts = per_ts
                .iter()
                .filter(|o| o.label != t.label && o.delta_kcal.is_some_and(|x| (x - d).abs() <= TIE_KCAL_MOL))
                .map(|o| o.label.clone())
                .collect();
            let value = SpanValue {
                span_kcal: d,
                tdts: t.label.clone(),
                tdi: t.tdi.clone().unwrap_or_default(),
                tied_tdts,
                tied_tdi: t.tied_tdi.clone(),
            };
            (Some(value), None)
        }
        None if per_ts.is_empty() => (None, Some("the profile has no ts point".to_string())),
        None => (None, Some("no ts point has a preceding min point".to_string())),
    };
    SpanResult { span, reason, per_ts, definition: SPAN_DEFINITION }
}

// ---------------------------------------------------------------------------------------------
// Qualification (ADR-032 §2)
// ---------------------------------------------------------------------------------------------

/// The section title, the end line and the reference-frequency mark of ORCA's printed
/// thermochemistry, and the values the measured defaults print (`thermochemistry.md` §a; the line
/// shapes are those of `tests/fixtures/xver/opt_freq_water/v61{0,1}/mayer_tail.out`).
const THERMO_SECTION: &str = "THERMOCHEMISTRY AT";
const THERMO_SECTION_TEMPERATURE: &str = "298.15K";
const THERMO_END: &str = "Final Gibbs free energy";
const REFERENCE_FREQUENCY_MARK: &str = "using a reference frequency of";
const PRINTED_REFERENCE_FREQUENCY: &str = "100.0 cm-1";
const PRINTED_DEFAULTS: [(&str, &str); 4] = [
    ("Temperature", "298.15 K"),
    ("Pressure", "1.00 atm"),
    ("Quasi RRHO", "True"),
    ("Cut-Off Frequency", "1.00 cm^-1"),
];
/// The header lines the section prints whose value is not checked.
const PRINTED_UNCHECKED: [&str; 1] = ["Total Mass"];
/// The one non-key line the header block may hold, at most once and **only for a single-atom
/// member**: ORCA 6.1.1 prints it for a monatomic species directly under `Cut-Off Frequency` (the free
/// K⁺ `b432ad63`, `output.out:1228`; `orca/thermochemistry.md`, "A monatomic species prints an extra
/// header line"). It reports a geometric classification; the settings are still checked on their own
/// lines (Anton, option (b), narrowed to the measured single-atom case: a polyatomic member printing
/// it is refused, `LinearLineNotSingleAtom`).
const PRINTED_LINEAR_LINE: &str = "The molecule is recognized as being linear";
/// `|printed G − stored G|` at most, Eh. ORCA prints G with 8 decimals, so rounding alone moves it by
/// ≤ 5e-9 Eh from the `.property.txt` value; 1e-8 admits that and nothing a different job would match.
pub const PRINTED_G_TOL_EH: f64 = 1e-8;

fn clip_echo(s: &str) -> String {
    const MAX: usize = 60;
    if s.chars().count() <= MAX {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(MAX).collect::<String>())
    }
}

/// The last `THERMOCHEMISTRY AT` section of `tail` prints the measured defaults (ADR-032 §2.6):
/// its title is `298.15K`; its header block (the `<key> ... <value>` lines after the title, up to
/// the first blank line) holds exactly the keys of [`PRINTED_DEFAULTS`] with their values, plus
/// `Total Mass`, plus at most once [`PRINTED_LINEAR_LINE`] — and that line only when `atoms` (the
/// member's stored final-geometry atom count; `None` = not read) is exactly `Some(1)`, so it fails
/// closed; and between the title and `Final Gibbs free energy` exactly one line names the qRRHO
/// reference frequency, `100.0 cm-1`. Returns the G the section prints on its `Final Gibbs free
/// energy ... <G> Eh` line, Eh, which the caller ties to the stored G (rule #9: the checked section
/// is the stored number's).
pub(crate) fn check_printed_thermochemistry(tail: &str, atoms: Option<usize>) -> Result<f64, PrintedThermoProblem> {
    let lines: Vec<&str> = tail.lines().collect();
    let start = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with(THERMO_SECTION))
        .ok_or(PrintedThermoProblem::NoSection)?;
    let title = lines[start].trim()[THERMO_SECTION.len()..].trim();
    if title != THERMO_SECTION_TEMPERATURE {
        return Err(PrintedThermoProblem::SectionTemperature(clip_echo(title)));
    }
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with(THERMO_END))
        .map(|i| start + 1 + i)
        .ok_or(PrintedThermoProblem::NoEnd)?;
    let body = &lines[start + 1..end];

    let header = body
        .iter()
        .skip_while(|l| {
            let t = l.trim();
            t.is_empty() || t.bytes().all(|b| b == b'-')
        })
        .take_while(|l| !l.trim().is_empty());
    let mut printed: BTreeMap<String, String> = BTreeMap::new();
    let mut linear_lines = 0usize;
    for line in header {
        if line.split_whitespace().collect::<Vec<_>>().join(" ") == PRINTED_LINEAR_LINE {
            linear_lines += 1;
            if linear_lines > 1 {
                return Err(PrintedThermoProblem::DuplicateKey(PRINTED_LINEAR_LINE.to_string()));
            }
            if atoms != Some(1) {
                return Err(PrintedThermoProblem::LinearLineNotSingleAtom { atoms });
            }
            continue;
        }
        let (key, value) = line.split_once("...").ok_or_else(|| PrintedThermoProblem::HeaderShape(clip_echo(line.trim())))?;
        let key = key.trim().to_string();
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        let known = PRINTED_DEFAULTS.iter().any(|(k, _)| *k == key) || PRINTED_UNCHECKED.contains(&key.as_str());
        if !known {
            return Err(PrintedThermoProblem::UnknownKey(clip_echo(&key)));
        }
        if printed.insert(key.clone(), value).is_some() {
            return Err(PrintedThermoProblem::DuplicateKey(key));
        }
    }
    for (key, want) in PRINTED_DEFAULTS {
        match printed.get(key) {
            Some(v) if v == want => {}
            other => {
                return Err(PrintedThermoProblem::Value {
                    key: key.to_string(),
                    want: want.to_string(),
                    found: other.map(|v| clip_echo(v)),
                })
            }
        }
    }

    let refs: Vec<String> = body
        .iter()
        .filter_map(|l| l.split_once(REFERENCE_FREQUENCY_MARK).map(|(_, v)| v.split_whitespace().collect::<Vec<_>>().join(" ")))
        .collect();
    match refs.as_slice() {
        [v] if v == PRINTED_REFERENCE_FREQUENCY => {}
        _ => return Err(PrintedThermoProblem::ReferenceFrequency { found: refs.iter().map(|v| clip_echo(v)).collect() }),
    }

    printed_final_gibbs_eh(lines[end])
}

/// The G of a `Final Gibbs free energy         ...    -76.41517088 Eh` line, Eh (the unit is the
/// line's own literal, rule #11): exactly a finite number and `Eh` after the `...`.
fn printed_final_gibbs_eh(line: &str) -> Result<f64, PrintedThermoProblem> {
    let unreadable = || PrintedThermoProblem::FinalGibbsUnreadable(clip_echo(line.trim()));
    let (_, value) = line.split_once("...").ok_or_else(unreadable)?;
    match value.split_whitespace().collect::<Vec<_>>().as_slice() {
        [number, "Eh"] => number.parse::<f64>().ok().filter(|g| g.is_finite()).ok_or_else(unreadable),
        _ => Err(unreadable()),
    }
}

/// The ORCA version of `head` (the first `Program Version x.y.z`) is one of [`MEASURED_ORCA_VERSIONS`],
/// compared exactly (`6.1.10` is not `6.1.1`).
pub(crate) fn check_version(head: &str) -> Result<(), MemberProblem> {
    match parse_orca_version(head) {
        Some(v) if MEASURED_ORCA_VERSIONS.contains(&v.as_str()) => Ok(()),
        Some(v) => Err(MemberProblem::UnmeasuredVersion(v)),
        None => Err(MemberProblem::NoVersion),
    }
}

/// The blocks and keywords of §2.3 on the member's parsed header.
fn header_problems(header: &ParsedHeader, out: &mut Vec<MemberProblem>) {
    if !has_keyword(header, &OPT_FAMILY) {
        out.push(MemberProblem::NotOptimisation);
    }
    if !has_keyword(header, &FREQ_TYPE) {
        out.push(MemberProblem::NoFrequencies);
    }
    if !geom_leaves_a_stationary_point(header) {
        out.push(MemberProblem::GeomNotStationary);
    }
    for (_, name) in header.all_block_names() {
        if name == "freq" {
            out.push(MemberProblem::FreqBlock);
        } else if !ALLOWED_BLOCKS.contains(&name) {
            out.push(MemberProblem::BlockNotAllowed(name.to_string()));
        }
    }
    if let Some(k) = header.keywords().find(|k| k.to_ascii_lowercase().starts_with("mass")) {
        out.push(MemberProblem::MassKeyword(clip_echo(k)));
    }
}

/// A qualified member: the facts the arithmetic uses (the balances ran on [`Assessed`]).
#[derive(Debug, Clone)]
struct Qualified {
    signature: MethodSignature,
    g_eh: f64,
    imaginary_count: u32,
    has_optts: bool,
}

/// What qualification established for one job: every problem, plus whatever was readable for the
/// cross-member checks (signature, elements, charge).
#[derive(Debug, Clone, Default)]
struct Assessed {
    problems: Vec<MemberProblem>,
    signature: Option<MethodSignature>,
    elements: Option<Vec<String>>,
    charge: Option<i64>,
    has_optts: bool,
}

/// Every condition of ADR-032 §2.1–2.6 on one member. Admitted only when `problems` is empty.
fn assess(facts: Option<&MemberFacts>) -> Assessed {
    let mut a = Assessed::default();
    let Some(f) = facts else {
        a.problems.push(MemberProblem::UnknownJob);
        return a;
    };
    let p = &mut a.problems;

    if f.status != Some(JobStatus::Parsed) {
        p.push(MemberProblem::Status(f.status.map(|s| s.as_str().to_string())));
    }

    // The charge, strict, as its own refusal (it is also what `header_of_input` reads first).
    match locate_charge_mult(&f.input_content) {
        Ok(cm) => a.charge = Some(cm.charge),
        Err(e) => p.push(MemberProblem::Charge(e.kind_and_line())),
    }

    // The header: the method level (strict), the keywords and the blocks (§2.1–2.3).
    match header_of_input(&f.input_content) {
        Err(e) => p.push(MemberProblem::Header(e.to_string())),
        Ok(outside) => {
            match MethodSignature::of_level_text(&outside) {
                Ok(sig) => a.signature = Some(sig),
                Err(e) => p.push(MemberProblem::Level(e.to_string())),
            }
            let header = parse_header(&outside);
            header_problems(&header, p);
            a.has_optts = has_keyword(&header, &["optts"]);
        }
    }

    // Plain atoms (§2.4): every coordinate row's element token is an element.
    let input_elements: Option<Vec<String>> = match read_coordinate_block(&f.input_content) {
        Ok(block) => match block.rows.iter().position(|(el, _)| z_of(&normalise_element(el)).is_none()) {
            Some(atom) => {
                p.push(MemberProblem::AtomToken { atom });
                None
            }
            None => Some(block.rows.iter().map(|(el, _)| normalise_element(el)).collect()),
        },
        // Unreadable: `header_of_input` (above) already refuses the member.
        Err(_) => None,
    };

    if f.converged != Some(true) {
        p.push(MemberProblem::NotConverged(f.converged));
    }
    if f.earlier_not_converged != Some(false) {
        p.push(MemberProblem::EarlierNotConverged(f.earlier_not_converged));
    }
    if !f.free_energy_g_eh.is_some_and(f64::is_finite) {
        p.push(MemberProblem::MissingFreeEnergy);
    }
    if !f.temperature_k.is_some_and(|t| (t - STANDARD_TEMPERATURE_K).abs() <= TEMPERATURE_TOL_K) {
        p.push(MemberProblem::Temperature(f.temperature_k));
    }
    if f.imaginary_count.is_none() {
        p.push(MemberProblem::MissingImaginaryCount);
    }
    if let Some(s) = f.scale_factor {
        if s != 1.0 {
            p.push(MemberProblem::ScaleFactor(s));
        }
    }
    match &f.final_geometry_elements {
        Some(els) if !els.is_empty() && els.iter().all(|e| z_of(&normalise_element(e)).is_some()) => {
            let stored: Vec<String> = els.iter().map(|e| normalise_element(e)).collect();
            // Rule #9: the stored geometry is this input's molecule, atom for atom in order (the
            // comparison of `mcp::resolve::check_elements`, whose signature takes a `Job` and
            // `SourceAtom`s; here both sides are already element lists).
            if let Some(input) = &input_elements {
                if let Some(index) = first_difference(input, &stored) {
                    p.push(MemberProblem::ElementSequence {
                        index,
                        input_atoms: input.len(),
                        stored_atoms: stored.len(),
                    });
                }
            }
            a.elements = Some(stored);
        }
        _ => p.push(MemberProblem::Geometry),
    }

    // The output (§2.5, §2.6).
    match &f.output_head {
        None => p.push(MemberProblem::NoOutputHead),
        Some(head) => {
            if let Err(e) = check_version(head) {
                p.push(e);
            }
        }
    }
    match &f.output_tail {
        None => p.push(MemberProblem::NoOutputTail),
        // The atom count of the stored final geometry as read above (`None` when it did not read,
        // already refused as `Geometry`): the linear line is admitted only for one atom.
        Some(tail) => match check_printed_thermochemistry(tail, a.elements.as_ref().map(Vec::len)) {
            Err(e) => p.push(MemberProblem::PrintedThermo(e)),
            // Rule #9: the section checked above is the stored G's own (a missing stored G is
            // already `MissingFreeEnergy`).
            Ok(printed) => {
                if let Some(stored) = f.free_energy_g_eh.filter(|g| g.is_finite()) {
                    if (printed - stored).abs() > PRINTED_G_TOL_EH {
                        p.push(MemberProblem::PrintedGibbsMismatch { printed, stored });
                    }
                }
            }
        },
    }
    a
}

/// The first index at which two element sequences differ (a length difference counts at the shorter
/// one's end), or `None` when they are equal.
fn first_difference(a: &[String], b: &[String]) -> Option<usize> {
    match a.iter().zip(b).position(|(x, y)| x != y) {
        Some(i) => Some(i),
        None if a.len() != b.len() => Some(a.len().min(b.len())),
        None => None,
    }
}

impl Assessed {
    fn qualified(&self, facts: &MemberFacts) -> Option<Qualified> {
        if !self.problems.is_empty() {
            return None;
        }
        Some(Qualified {
            signature: self.signature.clone()?,
            g_eh: facts.free_energy_g_eh?,
            imaginary_count: facts.imaginary_count?,
            has_optts: self.has_optts,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// The request's own checks (ADR-032 §1)
// ---------------------------------------------------------------------------------------------

/// The request's own checks (ADR-032 §1), every problem gathered; the zero's index when there is none.
/// `compute_profile` runs it first; `get_profile` also runs it before reading anything.
pub(crate) fn validate(req: &ProfileRequest) -> Result<usize, Vec<InputProblem>> {
    let mut out = Vec::new();
    let n = req.points.len();
    if !(MIN_POINTS..=MAX_POINTS).contains(&n) {
        out.push(InputProblem::PointCount(n));
    }
    // Each label's first point, so a repeat names the point it collides with (never the label).
    let mut first_of: HashMap<&str, usize> = HashMap::new();
    let mut roles: HashMap<&str, Role> = HashMap::new();
    let mut two_roles: Vec<InputProblem> = Vec::new();
    let mut any_solvent = false;
    for (i, p) in req.points.iter().enumerate() {
        let chars = p.label.chars().count();
        if chars == 0 || chars > LABEL_MAX_CHARS {
            out.push(InputProblem::LabelLength { index: i });
        }
        match first_of.get(p.label.as_str()) {
            Some(&first) => out.push(InputProblem::DuplicateLabel { index: i, first }),
            None => {
                first_of.insert(p.label.as_str(), i);
            }
        }
        if p.members.is_empty() || p.members.len() > MAX_MEMBERS {
            out.push(InputProblem::MemberCount { index: i, count: p.members.len() });
        }
        let mut in_point = HashSet::new();
        for (k, m) in p.members.iter().enumerate() {
            if ident(&m.job_id).is_err() {
                out.push(InputProblem::JobId { index: i, member: k });
            }
            if !(1..=MAX_COUNT).contains(&m.count) {
                out.push(InputProblem::Count { index: i, job_id: m.job_id.clone(), count: m.count });
            }
            if !in_point.insert(m.job_id.as_str()) {
                out.push(InputProblem::JobTwiceInPoint { index: i, job_id: m.job_id.clone() });
            }
            if let Some(r) = roles.insert(m.job_id.as_str(), m.role) {
                let reported = two_roles.iter().any(|t| t.job_id() == Some(m.job_id.as_str()));
                if r != m.role && !reported {
                    two_roles.push(InputProblem::JobTwoRoles { index: i, job_id: m.job_id.clone() });
                }
            }
            any_solvent |= m.role == Role::Solvent;
        }
    }
    out.extend(two_roles);
    let zero = match &req.zero {
        None => 0,
        Some(z) => match req.points.iter().position(|p| &p.label == z) {
            Some(i) => i,
            None => {
                out.push(InputProblem::UnknownZero);
                0
            }
        },
    };
    match (any_solvent, req.solvent_concentration_m) {
        (true, None) => out.push(InputProblem::ConcentrationMissing),
        (false, Some(_)) => out.push(InputProblem::ConcentrationUnused),
        (true, Some(s)) if !(s.is_finite() && s > 0.0 && s <= MAX_SOLVENT_CONCENTRATION_M) => {
            out.push(InputProblem::ConcentrationRange(s))
        }
        _ => {}
    }
    if out.is_empty() {
        Ok(zero)
    } else {
        Err(out)
    }
}

// ---------------------------------------------------------------------------------------------
// The profile
// ---------------------------------------------------------------------------------------------

/// The profile of `req` from the members' already-read `facts` (keyed by job id). Every refusal —
/// the request's, each member's, the method, the solvent formula, the balances — is gathered before
/// any number is computed.
pub fn compute_profile(req: &ProfileRequest, facts: &HashMap<String, MemberFacts>) -> Result<Profile, ProfileError> {
    let zero_index = validate(req).map_err(ProfileError::Input)?;
    let mut refusals = Vec::new();

    // Each distinct job once, in order of first appearance, with every point that lists it.
    let mut order: Vec<&str> = Vec::new();
    let mut points_of: HashMap<&str, Vec<String>> = HashMap::new();
    for p in &req.points {
        for m in &p.members {
            let e = points_of.entry(m.job_id.as_str()).or_default();
            if e.is_empty() {
                order.push(m.job_id.as_str());
            }
            e.push(p.label.clone());
        }
    }
    let mut assessed: HashMap<&str, Assessed> = HashMap::new();
    for job in &order {
        let a = assess(facts.get(*job));
        for problem in &a.problems {
            refusals.push(Refusal::Member {
                points: points_of.get(job).cloned().unwrap_or_default(),
                job_id: job.to_string(),
                problem: problem.clone(),
            });
        }
        assessed.insert(job, a);
    }

    // The same method for every member whose signature reads.
    let mut reference: Option<(&str, &str, &MethodSignature)> = None;
    for p in &req.points {
        for m in &p.members {
            let Some(sig) = assessed.get(m.job_id.as_str()).and_then(|a| a.signature.as_ref()) else { continue };
            match reference {
                None => reference = Some((p.label.as_str(), m.job_id.as_str(), sig)),
                Some((rp, rj, rs)) if rs != sig && rj != m.job_id => {
                    let already = refusals
                        .iter()
                        .any(|r| matches!(r, Refusal::MixedMethod { job_id, .. } if job_id == &m.job_id));
                    if !already {
                        refusals.push(Refusal::MixedMethod {
                            point: p.label.clone(),
                            job_id: m.job_id.clone(),
                            signature: sig.display(),
                            reference_point: rp.to_string(),
                            reference_job_id: rj.to_string(),
                            reference_signature: rs.display(),
                        });
                    }
                }
                Some(_) => {}
            }
        }
    }

    // One formula for every solvent member.
    let mut formulas: Vec<(String, String)> = Vec::new();
    for job in &order {
        let is_solvent = req.points.iter().flat_map(|p| &p.members).any(|m| m.job_id == *job && m.role == Role::Solvent);
        if let (true, Some(els)) = (is_solvent, assessed.get(job).and_then(|a| a.elements.as_ref())) {
            formulas.push((job.to_string(), hill_formula(els)));
        }
    }
    if formulas.iter().any(|(_, f)| *f != formulas[0].1) {
        refusals.push(Refusal::SolventFormulas { formulas });
    }

    // The balances, for every point whose members (and the zero's) all read elements and charge.
    let readable = |p: &PointSpec| -> Option<(BTreeMap<String, i64>, i64)> {
        let mut atoms = BTreeMap::new();
        let mut charge = 0i64;
        for m in &p.members {
            let a = assessed.get(m.job_id.as_str())?;
            for e in a.elements.as_ref()? {
                *atoms.entry(e.clone()).or_insert(0) += i64::from(m.count);
            }
            charge += i64::from(m.count) * a.charge?;
        }
        Some((atoms, charge))
    };
    let zero_point = &req.points[zero_index];
    if let Some((zero_atoms, zero_charge)) = readable(zero_point) {
        for p in &req.points {
            let Some((atoms, charge)) = readable(p) else { continue };
            let difference: Vec<ElementDelta> = atoms
                .keys()
                .chain(zero_atoms.keys())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter_map(|e| {
                    let d = atoms.get(e).copied().unwrap_or(0) - zero_atoms.get(e).copied().unwrap_or(0);
                    (d != 0).then(|| ElementDelta { element: e.clone(), delta: d })
                })
                .collect();
            if !difference.is_empty() {
                refusals.push(Refusal::AtomBalance {
                    point: p.label.clone(),
                    zero: zero_point.label.clone(),
                    difference,
                });
            }
            if charge != zero_charge {
                refusals.push(Refusal::ChargeBalance {
                    point: p.label.clone(),
                    zero: zero_point.label.clone(),
                    charge,
                    zero_charge,
                });
            }
        }
    }

    if !refusals.is_empty() {
        return Err(ProfileError::Refused(refusals));
    }

    // Every member qualified: the numbers.
    let mut rows_in: Vec<Vec<(&MemberSpec, Qualified)>> = Vec::new();
    for p in &req.points {
        let mut members = Vec::new();
        for m in &p.members {
            let (Some(a), Some(f)) = (assessed.get(m.job_id.as_str()), facts.get(&m.job_id)) else {
                return Err(internal(&p.label, &m.job_id));
            };
            let q = a.qualified(f).ok_or_else(|| internal(&p.label, &m.job_id))?;
            members.push((m, q));
        }
        rows_in.push(members);
    }
    let t = STANDARD_TEMPERATURE_K;
    let rt_ln_vm = rt_ln_vm_kcal(t);
    let rt_ln_s = req.solvent_concentration_m.map(|s| rt_ln_s_kcal(t, s));
    let sums = |members: &[(&MemberSpec, Qualified)]| {
        let g: f64 = members.iter().map(|(m, q)| f64::from(m.count) * q.g_eh).sum();
        let n: i64 = members.iter().map(|(m, _)| i64::from(m.count)).sum();
        let n_solv: i64 = members.iter().filter(|(m, _)| m.role == Role::Solvent).map(|(m, _)| i64::from(m.count)).sum();
        (g, n, n_solv)
    };
    let (g_zero, n_zero, n_solv_zero) = sums(&rows_in[zero_index]);
    let method_signature = rows_in[zero_index].first().map(|(_, q)| q.signature.display()).unwrap_or_default();

    let mut points = Vec::new();
    for (p, members) in req.points.iter().zip(&rows_in) {
        let (g, n, n_solv) = sums(members);
        let dg_1atm = (g - g_zero) * HARTREE_TO_KCAL_MOL;
        let dn = n - n_zero;
        let dn_solv = n_solv - n_solv_zero;
        let corr_1m = dn as f64 * rt_ln_vm;
        let corr_solv = rt_ln_s.map_or(0.0, |s| dn_solv as f64 * s);
        let imaginary_modes: u32 = members.iter().map(|(m, q)| m.count * q.imaginary_count).sum();
        let mut warnings = Vec::new();
        match p.kind {
            PointKind::Ts if imaginary_modes != 1 => {
                warnings.push(format!("a ts point with {imaginary_modes} imaginary modes in total (expected 1)"))
            }
            PointKind::Min if imaginary_modes != 0 => {
                warnings.push(format!("a min point with {imaginary_modes} imaginary modes in total (expected 0)"))
            }
            _ => {}
        }
        if p.kind == PointKind::Ts && !members.iter().any(|(_, q)| q.has_optts) {
            warnings.push("a ts point with no OptTS member".to_string());
        }
        points.push(PointRow {
            label: p.label.clone(),
            kind: p.kind,
            members: members
                .iter()
                .map(|(m, q)| MemberRow {
                    job_id: m.job_id.clone(),
                    title: facts.get(&m.job_id).and_then(|f| f.title.clone()),
                    role: m.role,
                    count: m.count,
                    g_eh: q.g_eh,
                    imaginary_count: q.imaginary_count,
                })
                .collect(),
            g_point_eh: g,
            dg_1atm_kcal: dg_1atm,
            dn,
            dn_solv,
            corr_1m_kcal: corr_1m,
            corr_solv_kcal: corr_solv,
            dg_kcal: dg_1atm + corr_1m + corr_solv,
            imaginary_modes,
            warnings,
        });
    }

    let span_points: Vec<SpanPoint> =
        points.iter().map(|r| SpanPoint { label: &r.label, kind: r.kind, dg_kcal: r.dg_kcal }).collect();
    let span = linear_span(&span_points);

    Ok(Profile {
        zero: zero_point.label.clone(),
        method_signature,
        constants: ProfileConstants {
            temperature_k: t,
            gas_constant_kcal_mol_k: GAS_CONSTANT_KCAL_MOL_K,
            gas_constant_j_mol_k: GAS_CONSTANT_J_MOL_K,
            standard_pressure_pa: STANDARD_PRESSURE_PA,
            hartree_to_kcal_mol: HARTREE_TO_KCAL_MOL,
            molar_volume_l_mol: molar_volume_l_mol(t),
            rt_kcal: rt_kcal(t),
            rt_ln_vm_kcal: rt_ln_vm,
            solvent_concentration_m: req.solvent_concentration_m,
            rt_ln_s_kcal: rt_ln_s,
        },
        basis: BASIS_SENTENCE,
        points,
        span,
    })
}

fn internal(point: &str, job: &str) -> ProfileError {
    ProfileError::Internal(format!("point `{point}`, job {job}: qualified, but its facts are missing at the arithmetic"))
}

#[cfg(test)]
mod tests;
