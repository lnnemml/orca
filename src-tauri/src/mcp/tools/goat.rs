//! The core of `get_goat_ensemble` (ADR-027 W1-M amendment, item 5): a GOAT job's conformer ensemble
//! as energies, ΔE and electronic Boltzmann weights — no coordinates — checked on every call against
//! ORCA's own "Final ensemble info" table. `get_goat_ensemble` checks the job (terminal
//! success) and reads its directory under the lock ([`goat_job_conn`]), then calls [`goat_ensemble_at`] without it.
//!
//! **Sources.** The ensemble is `input.finalensemble.xyz`, read by `read_ensemble_text` (8 MB cap)
//! and parsed by the same `XyzFile` reader `job:<id>/goat:<k>` resolves through, so member `k` here
//! is frame `k` there. Each comment is `<energy> converged=<bool>`, the energy the leading token in
//! **Eh** (measured, `wiki/orca/goat.md`, probe 2026-12-06). `output.out` is **streamed** for the
//! block and the scan stops at its terminator (rule #5).
//!
//! **The unit check (rule #11; F4: refused when it cannot run).** The block's regexes are the ones
//! recorded in `goat.md`. Checks, each a named refusal: table rows = xyz frames; `k` contiguous from 0;
//! every comment energy finite; |E₀ − `Lowest energy conformer … Eh`| ≤ [`LOWEST_ENERGY_TOL_EH`]; for
//! every row |ΔE_comment − ΔE_table| ≤ [`DELTA_E_TOL_KCAL_MOL`]. A failed check whose ratio lies near
//! a unit factor ([`UNIT_RATIOS`]) is named as a unit failure. No block, no terminator or no
//! `output.out` is refused: an ensemble is never served unchecked.
//!
//! **Post-conditions.** The comment energies are non-decreasing (degenerate conformers may tie), so
//! member 0 is the lowest. When every degeneracy is 1, the weights equal ORCA's `% total` within
//! [`PERCENT_TOTAL_TOL`] percentage points (measured: 0.00498 max over 793 rows); with any
//! degeneracy above 1 that check is skipped and said so (`population_check`).
//!
//! **The weighting is a Rust port of `deltaEKcal` / `boltzmannWeights` (`src/scene/ensemble.ts`)**
//! — two implementations, held equal by the parity test on a shared golden file
//! (`tests/fixtures/goat/boltzmann_parity.json`, asserted by both `goat_tests.rs` and
//! `src/scene/ensemble.parity.test.ts`). ΔE and the weights are computed over the **whole**
//! ensemble, then paged.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use regex::Regex;
use serde::Serialize;
use thiserror::Error;

use super::{clip, page_limit, within_cap, ToolError, RESULT_CAP_BYTES};
use crate::commands::jobs::read_ensemble_text;
use crate::parse::units::HARTREE_TO_KCAL_MOL;
use crate::parse::xyz::XyzFile;
use crate::results::input_is_goat;

/// Members per page: the default and the maximum.
pub const GOAT_MEMBERS_MAX: u32 = 200;
/// R in kcal/(mol·K) (CODATA), as `GAS_CONSTANT_KCAL` in `ensemble.ts`.
pub const GAS_CONSTANT_KCAL_MOL_K: f64 = 1.987204259e-3;
/// The weights' temperature, K, as `ROOM_TEMPERATURE_K` in `ensemble.ts` and ORCA's table.
pub const ROOM_TEMPERATURE_K: f64 = 298.15;
/// E₀ against ORCA's `Lowest energy conformer` (printed with 6 decimals), Eh.
pub const LOWEST_ENERGY_TOL_EH: f64 = 1e-6;
/// Each ΔE against the table's (printed with 3 decimals; observed within 0.0005), kcal/mol.
pub const DELTA_E_TOL_KCAL_MOL: f64 = 0.001;
/// Each weight against the table's `% total` (printed with 2 decimals; observed within 0.00498),
/// percentage points.
pub const PERCENT_TOTAL_TOL: f64 = 0.01;
/// The method level (the input's `!` lines) is cut to this many serialised bytes.
pub const METHOD_LEVEL_MAX_BYTES: usize = 120;
/// A failed check whose ratio is within this fraction of one of [`UNIT_RATIOS`] names that unit.
pub const UNIT_RATIO_REL: f64 = 0.01;
/// The ratios a wrong energy unit gives (comment / expected), with what each means.
pub const UNIT_RATIOS: [(f64, &str); 4] = [
    (HARTREE_TO_KCAL_MOL, "the comment energies read as kcal/mol, not Eh (ratio ≈ 627.5)"),
    (1.0 / HARTREE_TO_KCAL_MOL, "the comment energies are 1/627.5 of Eh (a kcal/mol → Eh conversion applied twice)"),
    (2625.499639, "the comment energies read as kJ/mol, not Eh (ratio ≈ 2625.5)"),
    (27.211386246, "the comment energies read as eV, not Eh (ratio ≈ 27.21)"),
];

/// One ensemble member as its comment line gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct CommentMember {
    /// The leading token, Eh; `NaN` when it is not a finite number (never invented).
    pub energy_eh: f64,
    /// `converged=true|false`; `None` when the comment carries no such flag.
    pub converged: Option<bool>,
}

/// One row of ORCA's "Final ensemble info" table.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockRow {
    pub k: usize,
    pub delta_e_kcal_mol: f64,
    pub degeneracy: u32,
    pub percent_total: f64,
}

/// The "Final ensemble info" block of `output.out`.
#[derive(Debug, Clone, PartialEq)]
pub struct FinalEnsembleBlock {
    pub rows: Vec<BlockRow>,
    /// `Lowest energy conformer : <E> Eh`.
    pub lowest_energy_eh: f64,
}

/// Why the ensemble is not served.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum GoatRefusal {
    #[error("job {0}'s input has no GOAT keyword on a `!` line; get_goat_ensemble reads GOAT jobs only")]
    NotGoat(String),
    #[error("job {0} has no input.finalensemble.xyz")]
    NoEnsemble(String),
    #[error("the ensemble file does not parse: {0}")]
    Unparsable(String),
    #[error("job {0} has no output.out, so the unit check of its comment energies cannot run (refused, never served unchecked)")]
    NoOutput(String),
    #[error("output.out has no \"Final ensemble info\" block, so the unit check cannot run (refused, never served unchecked)")]
    NoBlock,
    #[error("the \"Final ensemble info\" block has no `Lowest energy conformer … Eh` line after it; the layout is not the measured one")]
    NoTerminator,
    #[error("the table has {rows} rows but the ensemble file has {frames} members")]
    RowCount { rows: usize, frames: usize },
    #[error("the table's row {position} is conformer {k}, not {position}: the rows are not contiguous from 0")]
    NotContiguous { position: usize, k: usize },
    #[error("member {0} has no finite energy on its comment line")]
    NonFiniteEnergy(usize),
    #[error("unit check failed: {why}")]
    Unit { why: String },
    #[error("member {k}'s energy {e_k} Eh is below member {prev}'s {e_prev} Eh: the ensemble is not in ascending order")]
    NotAscending { prev: usize, e_prev: f64, k: usize, e_k: f64 },
    #[error("member {k}'s weight is {weight_pp:.4} % against ORCA's {orca_pp:.2} % total, beyond {PERCENT_TOTAL_TOL} percentage points")]
    Population { k: usize, weight_pp: f64, orca_pp: f64 },
}

impl From<GoatRefusal> for ToolError {
    fn from(r: GoatRefusal) -> ToolError {
        ToolError::refused(r.to_string())
    }
}

/// The members of an ensemble file, in file order.
pub fn comment_members(ensemble_text: &str) -> Result<Vec<CommentMember>, GoatRefusal> {
    let xyz = XyzFile::parse(ensemble_text).map_err(|e| GoatRefusal::Unparsable(e.to_string()))?;
    let members: Vec<CommentMember> = xyz
        .frame_comments()
        .iter()
        .map(|c| {
            let mut tokens = c.split_whitespace();
            let energy_eh = tokens.next().and_then(|t| t.parse::<f64>().ok()).filter(|e| e.is_finite()).unwrap_or(f64::NAN);
            let converged = c.split_whitespace().find_map(|t| match t {
                "converged=true" => Some(true),
                "converged=false" => Some(false),
                _ => None,
            });
            CommentMember { energy_eh, converged }
        })
        .collect();
    if members.is_empty() {
        return Err(GoatRefusal::Unparsable("no frames".into()));
    }
    Ok(members)
}

struct BlockRegexes {
    header: Regex,
    row: Regex,
    terminator: Regex,
}

fn block_regexes() -> BlockRegexes {
    // `wiki/orca/goat.md`, measured on 28 stored dirs. Constant patterns: they compile.
    let re = |p: &str| Regex::new(p).expect("a constant pattern");
    BlockRegexes {
        header: re(r"^\s*#\s*Final ensemble info\s*#\s*$"),
        row: re(r"^\s+(\d+)\s+(-?\d+\.\d+)\s+(\d+)\s+(\d+\.\d+)\s+(\d+\.\d+)\s*$"),
        terminator: re(r"^\s*Lowest energy conformer\s*:\s*(-?\d+\.\d+)\s*Eh"),
    }
}

/// Stream `reader` for the first "Final ensemble info" block and stop at its terminator (rule #5).
/// `Ok(None)`: no block. Lines between the header and the terminator that are not rows (the column
/// heads, the rule, "Conformers below …") are skipped; a row the regex does not match is missing
/// from `rows`, and the row-count check then refuses.
pub fn scan_final_ensemble_block<R: BufRead>(mut reader: R) -> Result<Option<FinalEnsembleBlock>, ToolError> {
    let re = block_regexes();
    let mut buf: Vec<u8> = Vec::new();
    let mut inside = false;
    let mut rows: Vec<BlockRow> = Vec::new();
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).map_err(|e| ToolError::App(e.into()))?;
        if n == 0 {
            return if inside { Err(GoatRefusal::NoTerminator.into()) } else { Ok(None) };
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(['\n', '\r']);
        if !inside {
            inside = re.header.is_match(line);
            continue;
        }
        if let Some(c) = re.terminator.captures(line) {
            let lowest_energy_eh = c[1].parse().map_err(|_| GoatRefusal::NoTerminator)?;
            return Ok(Some(FinalEnsembleBlock { rows, lowest_energy_eh }));
        }
        if let Some(c) = re.row.captures(line) {
            // Each group matched digits (and a point), so it parses; a failure is a bad row, not a guess.
            let parsed = (c[1].parse(), c[2].parse(), c[3].parse(), c[4].parse());
            if let (Ok(k), Ok(delta_e_kcal_mol), Ok(degeneracy), Ok(percent_total)) = parsed {
                rows.push(BlockRow { k, delta_e_kcal_mol, degeneracy, percent_total });
            }
        }
    }
}

/// ΔE of each member against member 0, kcal/mol: `deltaEKcal` of `ensemble.ts`, ported (`NaN`
/// passes through).
pub fn delta_e_kcal(energies_eh: &[f64]) -> Vec<f64> {
    let Some(&e0) = energies_eh.first() else { return Vec::new() };
    energies_eh.iter().map(|e| (e - e0) * HARTREE_TO_KCAL_MOL).collect()
}

/// Boltzmann weights at `temp_k`: `boltzmannWeights` of `ensemble.ts`, ported. ΔE against member 0;
/// a `NaN` energy gets weight `NaN` and drops out of the sum. `None` for a temperature that is not
/// positive (the TS throws).
pub fn boltzmann_weights(energies_eh: &[f64], temp_k: f64) -> Option<Vec<f64>> {
    if temp_k.is_nan() || temp_k <= 0.0 {
        return None;
    }
    let rt = GAS_CONSTANT_KCAL_MOL_K * temp_k;
    let boltz: Vec<f64> = delta_e_kcal(energies_eh).iter().map(|d| (-d / rt).exp()).collect();
    let z: f64 = boltz.iter().filter(|b| !b.is_nan()).sum();
    Some(boltz.iter().map(|b| b / z).collect())
}

/// The unit meant by `ratio`, if it lies near one of [`UNIT_RATIOS`].
pub fn named_unit_ratio(ratio: f64) -> Option<&'static str> {
    UNIT_RATIOS.iter().find(|(r, _)| ((ratio / r) - 1.0).abs() <= UNIT_RATIO_REL).map(|(_, why)| *why)
}

/// Whether ORCA's `% total` was compared with the weights.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PopulationCheck {
    /// Every degeneracy is 1 and every weight matched `% total` within [`PERCENT_TOTAL_TOL`].
    MatchedOrcaPercentTotal,
    /// A degeneracy above 1: ORCA's handling is not measured, so the weights are served as defined.
    SkippedDegeneracyAboveOne,
}

/// The checks of the module docs, on the members and the block, with the weights (whole ensemble).
pub fn check_against_block(members: &[CommentMember], block: &FinalEnsembleBlock, weights: &[f64]) -> Result<PopulationCheck, GoatRefusal> {
    if block.rows.len() != members.len() {
        return Err(GoatRefusal::RowCount { rows: block.rows.len(), frames: members.len() });
    }
    for (position, row) in block.rows.iter().enumerate() {
        if row.k != position {
            return Err(GoatRefusal::NotContiguous { position, k: row.k });
        }
    }
    if let Some(k) = members.iter().position(|m| !m.energy_eh.is_finite()) {
        return Err(GoatRefusal::NonFiniteEnergy(k));
    }
    let e0 = members[0].energy_eh;
    if (e0 - block.lowest_energy_eh).abs() > LOWEST_ENERGY_TOL_EH {
        let ratio = e0 / block.lowest_energy_eh;
        let why = match named_unit_ratio(ratio) {
            Some(unit) => format!("{unit}: member 0's comment energy is {e0}, ORCA's lowest energy conformer is {} Eh", block.lowest_energy_eh),
            None => format!(
                "member 0's comment energy {e0} is not ORCA's lowest energy conformer {} Eh within {LOWEST_ENERGY_TOL_EH} (ratio {ratio:.6})",
                block.lowest_energy_eh
            ),
        };
        return Err(GoatRefusal::Unit { why });
    }
    for (k, (m, row)) in members.iter().zip(&block.rows).enumerate() {
        let de = (m.energy_eh - e0) * HARTREE_TO_KCAL_MOL;
        if (de - row.delta_e_kcal_mol).abs() > DELTA_E_TOL_KCAL_MOL {
            let named = (row.delta_e_kcal_mol.abs() >= 0.1).then(|| named_unit_ratio(de / row.delta_e_kcal_mol)).flatten();
            let why = match named {
                Some(unit) => format!("{unit}: member {k}'s ΔE is {de:.4} kcal/mol from the comments, {:.3} in ORCA's table", row.delta_e_kcal_mol),
                None => format!(
                    "member {k}'s ΔE is {de:.4} kcal/mol from the comments, {:.3} in ORCA's table, beyond {DELTA_E_TOL_KCAL_MOL}",
                    row.delta_e_kcal_mol
                ),
            };
            return Err(GoatRefusal::Unit { why });
        }
    }
    for k in 1..members.len() {
        let (e_prev, e_k) = (members[k - 1].energy_eh, members[k].energy_eh);
        if e_k < e_prev {
            return Err(GoatRefusal::NotAscending { prev: k - 1, e_prev, k, e_k });
        }
    }
    if block.rows.iter().any(|r| r.degeneracy != 1) {
        return Ok(PopulationCheck::SkippedDegeneracyAboveOne);
    }
    for (k, (w, row)) in weights.iter().zip(&block.rows).enumerate() {
        let weight_pp = 100.0 * w;
        if !weight_pp.is_finite() || (weight_pp - row.percent_total).abs() > PERCENT_TOTAL_TOL {
            return Err(GoatRefusal::Population { k, weight_pp, orca_pp: row.percent_total });
        }
    }
    Ok(PopulationCheck::MatchedOrcaPercentTotal)
}

/// One member as `get_goat_ensemble` serves it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoatMemberView {
    /// The `k` of `job:<id>/goat:<k>`.
    pub member_index: usize,
    pub energy_eh: f64,
    pub delta_e_kcal_mol: f64,
    /// Electronic-energy Boltzmann weight at 298.15 K over the whole ensemble; not a free-energy population.
    pub boltzmann_weight_electronic: f64,
    pub converged: Option<bool>,
    /// ORCA's `Degen.` column for this conformer.
    pub degeneracy_count: u32,
}

/// `get_goat_ensemble`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoatEnsembleView {
    pub job_id: String,
    /// The input's `!` lines: the level the energies are at (an xTB ΔE is not a DFT ΔE).
    pub method_level: String,
    pub method_level_truncated: bool,
    pub member_count: usize,
    pub temperature_k: f64,
    pub offset: usize,
    pub limit: u32,
    pub next_offset: Option<usize>,
    pub members: Vec<GoatMemberView>,
    /// What the unit check compared, every call.
    pub unit_check: String,
    pub population_check: PopulationCheck,
}

/// The input's `!` lines (each without a trailing `#` comment), joined by a space.
fn method_level(input: &str) -> String {
    input
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| l.starts_with('!'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The view from the job's input, its ensemble text and a reader over its `output.out` (`None`: no
/// such file). Pure but for the streamed read. See the module docs.
pub fn goat_ensemble_view<R: BufRead>(
    job_id: &str,
    input_content: &str,
    ensemble_text: &str,
    output: Option<R>,
    offset: Option<usize>,
    limit: Option<u32>,
) -> Result<GoatEnsembleView, ToolError> {
    if !input_is_goat(input_content) {
        return Err(GoatRefusal::NotGoat(job_id.to_string()).into());
    }
    if ensemble_text.trim().is_empty() {
        return Err(GoatRefusal::NoEnsemble(job_id.to_string()).into());
    }
    let members = comment_members(ensemble_text)?;
    let Some(output) = output else { return Err(GoatRefusal::NoOutput(job_id.to_string()).into()) };
    let block = scan_final_ensemble_block(output)?.ok_or(GoatRefusal::NoBlock)?;

    let energies: Vec<f64> = members.iter().map(|m| m.energy_eh).collect();
    let deltas = delta_e_kcal(&energies);
    let weights = boltzmann_weights(&energies, ROOM_TEMPERATURE_K)
        .ok_or_else(|| ToolError::App(crate::error::AppError::Internal("the weights' temperature is not positive".into())))?;
    let population_check = check_against_block(&members, &block, &weights)?;

    let offset = offset.unwrap_or(0);
    let limit = page_limit(limit, GOAT_MEMBERS_MAX, GOAT_MEMBERS_MAX);
    let page: Vec<GoatMemberView> = (offset..members.len().min(offset.saturating_add(limit as usize)))
        .map(|k| GoatMemberView {
            member_index: k,
            energy_eh: members[k].energy_eh,
            delta_e_kcal_mol: deltas[k],
            boltzmann_weight_electronic: weights[k],
            converged: members[k].converged,
            degeneracy_count: block.rows[k].degeneracy,
        })
        .collect();
    let end = offset + page.len();
    let (level, method_level_truncated) = clip(&method_level(input_content), METHOD_LEVEL_MAX_BYTES);
    let view = GoatEnsembleView {
        job_id: job_id.to_string(),
        method_level: level,
        method_level_truncated,
        member_count: members.len(),
        temperature_k: ROOM_TEMPERATURE_K,
        offset,
        limit,
        next_offset: (!page.is_empty() && end < members.len()).then_some(end),
        members: page,
        unit_check: format!(
            "comment energies are Eh: member 0 matches ORCA's lowest energy conformer ({} Eh) within {LOWEST_ENERGY_TOL_EH} Eh, \
             and all {} ΔE match the Final ensemble info table within {DELTA_E_TOL_KCAL_MOL} kcal/mol",
            block.lowest_energy_eh,
            block.rows.len()
        ),
        population_check,
    };
    within_cap(view, RESULT_CAP_BYTES)
}

/// [`goat_ensemble_view`] over job `job_id`'s directory: the ensemble through `read_ensemble_text`,
/// `output.out` streamed. Takes no lock.
pub fn goat_ensemble_at(
    job_id: &str,
    job_dir: &Path,
    input_content: &str,
    offset: Option<usize>,
    limit: Option<u32>,
) -> Result<GoatEnsembleView, ToolError> {
    let dir = job_dir.to_str().ok_or_else(|| ToolError::refused(format!("job {job_id}'s directory is not UTF-8")))?;
    let text = read_ensemble_text(job_id, Some(dir)).map_err(ToolError::App)?;
    let out = job_dir.join("output.out");
    let output = if out.exists() { Some(BufReader::new(File::open(&out).map_err(|e| ToolError::App(e.into()))?)) } else { None };
    goat_ensemble_view(job_id, input_content, &text, output, offset, limit)
}

/// What `get_goat_ensemble` reads under the lock: the job's directory and input, after checking it
/// ended in success (`completed` or `parsed`: a GOAT job may reach either, `debugging/017`). The
/// files are read after the lock is released ([`goat_ensemble_at`]).
pub fn goat_job_conn(conn: &rusqlite::Connection, job_id: &str) -> Result<(std::path::PathBuf, String), ToolError> {
    let job = crate::commands::jobs::get_job_conn(conn, job_id).map_err(ToolError::from_app)?;
    if !job.status.is_terminal_success() {
        return Err(ToolError::refused(format!(
            "job {}: it has not ended in success (status {}), so it has no final ensemble",
            super::echo(job_id),
            job.status.as_str()
        )));
    }
    let dir = job.job_dir.ok_or_else(|| ToolError::refused(format!("job {} has no job directory", super::echo(job_id))))?;
    Ok((std::path::PathBuf::from(dir), job.input_content))
}
