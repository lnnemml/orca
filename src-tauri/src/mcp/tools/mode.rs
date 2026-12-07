//! The core of `get_mode` (ADR-027 W1-M amendment, item 3) and the `imaginary_mode_indices` helper
//! of `get_results`. Pure over the stored results (`FrequenciesJson`, `FinalGeometry`); `get_mode`
//! reads them from the database ([`mode_job_conn`], [`hess_masses`]) and calls [`get_mode_of`], over
//! [`mode_view`] and [`compare_modes`].
//!
//! **The layout (measured, `parse-sources.md`; `src/spectrum/mode.ts` `modeDisplacements`).**
//! `normal_modes` is the row-major `n × n` `.hess` matrix with `n = 3N`; **column** `k` is mode `k`,
//! row `3a + c` is atom `a`'s Cartesian component `c`: `v[a][c] = normal_modes[(3a + c) n + k]`. The
//! mode index is the index into `$vibrational_frequencies`, trans/rot zero modes included (the saddle
//! fixture's `6: -33.66`). The vectors are Cartesian, not mass-weighted, and normalised (Σ v² = 1).
//!
//! **Post-conditions (rule #9)**, each refused, never served: `normal_modes.len() == n²`,
//! `n == 3 · atom_count`, one frequency per mode, Σ v² within [`MODE_NORM_TOL`] of 1. A mode whose
//! frequency is exactly 0 (a translation or rotation) is refused. The per-atom shares of the squared
//! norm sum to 1, asserted as an internal error.
//!
//! **`compare_to` (F1, Anton: mass-weighted — amendment rev. 1).** `.hess` columns are Cartesian
//! displacements, each normalised, i.e. `x_k ∝ M^-½ l_k`, so `M^½ x_k` is the orthonormal
//! mass-weighted eigenvector: only there are two different modes of one job orthogonal (measured on
//! the saddle: raw max |cos| 0.618, mass-weighted 1.2e-11). So each Cartesian component is multiplied
//! by √m of its atom before the cosine, with ORCA's own masses from the `.hess` `$atoms` block
//! (`HessFile::masses_for`, read at call time; a missing `.hess` refuses by name). Post-condition
//! (rule #9), for each job: its mode is mass-weighted orthogonal to every other non-zero-frequency
//! mode within [`MASS_WEIGHTED_ORTHOGONALITY_TOL`]; with fewer than two vibrational modes the check
//! cannot run and the comparison is refused. `share_on_atoms` uses the same metric (V3, Anton); the
//! per-atom and group shares of [`mode_view`] stay Cartesian (where the displacement is).
//!
//! The mode vectors are in the `.hess` frame, which is `final_geometry` plus a pure translation
//! (`parse-sources.md`, the unit-3.12 gate); a job outside that measurement (any NEB variant, `UseSym`)
//! is named by [`outside_hess_frame`]. A rotation that superposes the second job's `final_geometry` on
//! the first's carries the second mode into the first's frame. Both jobs' `frequencies.elements` must
//! equal their `final_geometry.elements`; the compared atoms follow `compare_geometry`'s rules
//! ([`compared_indices`]); the second vector is rotated by the same `R` ([`Superposition::rotate`])
//! and the cosine ignores sign. With `rotation_determined: false` the cosine is withheld, with the
//! reason.

use serde::Serialize;

use super::compare::compared_indices;
use super::geometry::GEOMETRY_MAX_ATOMS;
use super::superpose::{dot, superpose, Superposition, SuperposeError, V3};
use super::ToolError;
use crate::error::AppError;
use crate::mcp::classify::SourceAtom;
use crate::results::{FinalGeometry, FrequenciesJson};

/// Σ v² over 3N is within this of 1 (the measured normalisation), else the stored mode is refused.
pub const MODE_NORM_TOL: f64 = 1e-6;
/// The per-atom list keeps atoms with at least this share of the squared norm.
pub const ATOM_SHARE_FLOOR: f64 = 0.001;
/// At most this many per-atom shares are listed.
pub const ATOM_SHARES_MAX: usize = 100;
/// At most this many `groups`.
pub const GROUPS_MAX: usize = 20;
/// The displacement vector's components are rounded to this many decimals.
pub const VECTOR_DECIMALS: i32 = 6;
/// A mode with less squared norm than this on the compared atoms has no direction there.
pub const MODE_ON_ATOMS_MIN: f64 = 1e-12;

/// One atom's share of the mode's squared norm.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AtomShare {
    pub atom_index: usize,
    pub share: f64,
}

/// One `groups` entry's share, in the order given; its indices are not echoed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupShare {
    pub group_index: usize,
    pub share: f64,
}

/// `get_mode`'s answer for one mode.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModeView {
    pub mode_index: usize,
    pub frequency_cm1: f64,
    pub atom_count: usize,
    /// Atoms with share ≥ [`ATOM_SHARE_FLOOR`], the largest first, at most [`ATOM_SHARES_MAX`].
    pub atom_shares: Vec<AtomShare>,
    /// 1 − the listed shares: what the atoms not listed carry.
    pub omitted_share: f64,
    pub group_shares: Vec<GroupShare>,
    /// Per atom `[x, y, z]`, Cartesian (not mass-weighted), dimensionless, 6 decimals; only on request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub displacement: Option<Vec<[f64; 3]>>,
}

/// The indices of the imaginary (negative-frequency) modes, the most negative first, ties in index
/// order — the order `get_results` lists `imaginary_freqs_cm1` in, so the two zip.
pub fn imaginary_mode_indices(f: &FrequenciesJson) -> Vec<usize> {
    let mut neg: Vec<(usize, f64)> = f.frequencies_cm.iter().copied().enumerate().filter(|(_, v)| *v < 0.0).collect();
    neg.sort_by(|a, b| a.1.total_cmp(&b.1));
    neg.into_iter().map(|(i, _)| i).collect()
}

/// Mode `mode_index`'s per-atom displacement after the post-conditions, with its frequency.
pub fn mode_column(f: &FrequenciesJson, mode_index: usize) -> Result<(Vec<V3>, f64), ToolError> {
    let n = f.n_modes;
    let atoms = f.elements.len();
    if n != 3 * atoms || f.normal_modes.len() != n * n || f.frequencies_cm.len() != n {
        return Err(ToolError::refused(format!(
            "the stored normal modes do not check: {} atoms, n_modes {n}, {} matrix entries (want {}), {} frequencies",
            atoms,
            f.normal_modes.len(),
            n * n,
            f.frequencies_cm.len()
        )));
    }
    if atoms > GEOMETRY_MAX_ATOMS {
        return Err(ToolError::refused(format!("{atoms} atoms, above get_mode's cap of {GEOMETRY_MAX_ATOMS}")));
    }
    if mode_index >= n {
        return Err(ToolError::refused(format!(
            "mode_index {mode_index} is out of range: the job has {n} modes, 0 to {n} exclusive (trans/rot zero modes included)"
        )));
    }
    let frequency = f.frequencies_cm[mode_index];
    if frequency == 0.0 {
        return Err(ToolError::refused(format!(
            "mode {mode_index} has frequency 0: a translation or rotation, not a vibration; get_results lists the imaginary_mode_indices"
        )));
    }
    let v: Vec<V3> = (0..atoms)
        .map(|a| [0, 1, 2].map(|c| f.normal_modes[(3 * a + c) * n + mode_index]))
        .collect();
    let norm_sq: f64 = v.iter().map(|x| dot(*x, *x)).sum();
    if !norm_sq.is_finite() || (norm_sq - 1.0).abs() > MODE_NORM_TOL {
        return Err(ToolError::refused(format!(
            "mode {mode_index}'s squared norm is {norm_sq}, not 1 within {MODE_NORM_TOL}: the stored mode is not the normalised .hess vector"
        )));
    }
    Ok((v, frequency))
}

fn squared(v: &[V3]) -> Vec<f64> {
    v.iter().map(|x| dot(*x, *x)).collect()
}

fn round_to(x: f64, decimals: i32) -> f64 {
    let s = 10f64.powi(decimals);
    (x * s).round() / s
}

/// `get_mode` for one mode: frequency, per-atom and group shares, the vector on request.
pub fn mode_view(
    f: &FrequenciesJson,
    mode_index: usize,
    groups: Option<&[Vec<usize>]>,
    include_vector: bool,
) -> Result<ModeView, ToolError> {
    let (v, frequency) = mode_column(f, mode_index)?;
    let atoms = v.len();
    let groups = groups.unwrap_or(&[]);
    if groups.len() > GROUPS_MAX {
        return Err(ToolError::refused(format!("{} groups, at most {GROUPS_MAX}", groups.len())));
    }
    for (g, members) in groups.iter().enumerate() {
        if members.is_empty() {
            return Err(ToolError::refused(format!("group {g} is empty")));
        }
        for (k, &i) in members.iter().enumerate() {
            if i >= atoms {
                return Err(ToolError::refused(format!(
                    "group {g}: atom index {i} is out of range, the job has {atoms} atoms (0-based)"
                )));
            }
            if members[..k].contains(&i) {
                return Err(ToolError::refused(format!("group {g}: atom index {i} is given twice")));
            }
        }
    }
    let sq = squared(&v);
    let total: f64 = sq.iter().sum();
    let shares: Vec<f64> = sq.iter().map(|s| s / total).collect();
    let sum: f64 = shares.iter().sum();
    if (sum - 1.0).abs() > 1e-9 {
        return Err(ToolError::App(AppError::Internal(format!("mode {mode_index}'s per-atom shares sum to {sum}, not 1"))));
    }
    let mut listed: Vec<AtomShare> = shares
        .iter()
        .enumerate()
        .filter(|(_, s)| **s >= ATOM_SHARE_FLOOR)
        .map(|(atom_index, &share)| AtomShare { atom_index, share })
        .collect();
    listed.sort_by(|a, b| b.share.total_cmp(&a.share).then(a.atom_index.cmp(&b.atom_index)));
    listed.truncate(ATOM_SHARES_MAX);
    let omitted_share = (1.0 - listed.iter().map(|s| s.share).sum::<f64>()).max(0.0);
    let group_shares = groups
        .iter()
        .enumerate()
        .map(|(group_index, members)| GroupShare { group_index, share: members.iter().map(|&i| shares[i]).sum() })
        .collect();
    let displacement = include_vector.then(|| v.iter().map(|x| x.map(|c| round_to(c, VECTOR_DECIMALS))).collect());
    Ok(ModeView {
        mode_index,
        frequency_cm1: frequency,
        atom_count: atoms,
        atom_shares: listed,
        omitted_share,
        group_shares,
        displacement,
    })
}

/// One side of a mode comparison: a job's stored frequencies, final geometry and the mode, with the
/// `.hess` `$atoms` masses (`HessFile::masses_for`, read at call time; `None` when the job has no
/// `.hess`, which refuses the comparison by name).
#[derive(Debug, Clone, Copy)]
pub struct ModeSide<'a> {
    pub frequencies: &'a FrequenciesJson,
    pub final_geometry: &'a FinalGeometry,
    pub mode_index: usize,
    pub masses: Option<&'a [f64]>,
}

/// A compared mode: its frequency and its share of the mass-weighted squared norm on the compared
/// atoms.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModeOnAtoms {
    pub mode_index: usize,
    pub frequency_cm1: f64,
    pub share_on_atoms: f64,
}

/// `compare_to`'s answer: the first mode against the second, over the compared atoms.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModeComparison {
    pub atom_count: usize,
    /// The alignment of the second job's final geometry on the first's.
    pub rmsd_ang: f64,
    pub rotation_determined: bool,
    /// Mass-weighted |cos| between the two modes over the compared atoms, the second rotated into
    /// the first's frame; `None` with `abs_cos_withheld` when it is not defined.
    pub abs_cos: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abs_cos_withheld: Option<String>,
    /// The first mode, then the second.
    pub modes: [ModeOnAtoms; 2],
}

/// Two modes of one job are orthogonal in the mass-weighted metric within this (measured ≤ 1.2e-11
/// on the saddle and ethane fixtures; 0.618 raw, 0.87 with permuted masses).
pub const MASS_WEIGHTED_ORTHOGONALITY_TOL: f64 = 1e-6;

/// Why a job lies outside the measured `.hess` frame (`final_geometry` plus a pure translation, the
/// unit-3.12 gate), read from the input's own tokens (ADR-027 W1-M amendment, item 3): any NEB variant
/// (`results::input_has_neb`, `!` lines), or `UseSym` as a case-insensitive whole token on **any** line
/// outside a `#` comment (`! … UseSym`, `%sym UseSym true end`; UseSym reorients,
/// `wiki/orca/usesym-atom-order.md`). No `%` block is parsed, so a nested `end` cannot hide it: the
/// scan may over-flag (a token in a coordinate block), never miss. `None`: inside the measurement.
/// Pure; `get_mode` refuses `compare_to` with the reason.
pub fn outside_hess_frame(input: &str) -> Option<&'static str> {
    if crate::results::input_has_neb(input) {
        return Some("an NEB job: its .hess frame is not measured against final_geometry");
    }
    let usesym = input.lines().any(|raw| {
        raw.split('#')
            .next()
            .unwrap_or("")
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|t| t.eq_ignore_ascii_case("usesym"))
    });
    usesym.then_some("a UseSym job: symmetry handling reorients the structure, outside the measured .hess frame")
}

/// Each atom's displacement multiplied by √m: the mass-weighted mode (M^½ x_k ∝ the orthonormal
/// eigenvector l_k, since `.hess` columns are x_k ∝ M^-½ l_k).
fn mass_weighted(v: &[V3], masses: &[f64]) -> Vec<V3> {
    v.iter().zip(masses).map(|(x, m)| x.map(|c| c * m.sqrt())).collect()
}

/// The side's masses, checked: one per atom, finite and > 0.
fn side_masses<'a>(side: &ModeSide<'a>, which: &str) -> Result<&'a [f64], ToolError> {
    let Some(m) = side.masses else {
        return Err(ToolError::refused(format!(
            "the {which} job has no .hess masses, so the mass-weighted cosine cannot be computed"
        )));
    };
    if m.len() != side.frequencies.elements.len() || m.iter().any(|x| !(x.is_finite() && *x > 0.0)) {
        return Err(ToolError::refused(format!(
            "the {which} job's .hess masses do not check: {} masses for {} atoms, each must be finite and > 0",
            m.len(),
            side.frequencies.elements.len()
        )));
    }
    Ok(m)
}

/// The post-condition (rule #9): the side's mode is orthogonal, mass-weighted, to every other
/// non-zero-frequency mode of its job; with fewer than two vibrational modes it cannot run.
pub fn check_mass_weighted_orthogonality(f: &FrequenciesJson, mode_index: usize, masses: &[f64], which: &str) -> Result<f64, ToolError> {
    let (v, _) = mode_column(f, mode_index)?;
    let u = mass_weighted(&v, masses);
    let nu = u.iter().map(|x| dot(*x, *x)).sum::<f64>().sqrt();
    let others: Vec<usize> = (0..f.n_modes).filter(|&k| k != mode_index && f.frequencies_cm[k] != 0.0).collect();
    if others.is_empty() {
        return Err(ToolError::refused(format!(
            "the {which} job has fewer than two vibrational modes, so the mass-weighted orthogonality check cannot run"
        )));
    }
    let n = f.n_modes;
    let mut worst = 0.0_f64;
    for k in others {
        let w: Vec<V3> = (0..v.len()).map(|a| [0, 1, 2].map(|c| f.normal_modes[(3 * a + c) * n + k] * masses[a].sqrt())).collect();
        let nw = w.iter().map(|x| dot(*x, *x)).sum::<f64>().sqrt();
        let cos = (u.iter().zip(&w).map(|(a, b)| dot(*a, *b)).sum::<f64>() / (nu * nw)).abs();
        if !cos.is_finite() || cos >= MASS_WEIGHTED_ORTHOGONALITY_TOL {
            return Err(ToolError::refused(format!(
                "the {which} job's mode {mode_index} is not orthogonal to its mode {k} in the mass-weighted metric (|cos| {cos:.3e}): \
                 the masses or the stored modes are not the .hess ones"
            )));
        }
        worst = worst.max(cos);
    }
    Ok(worst)
}

/// A side's final geometry as source atoms, after asserting it is in the frequencies' element order.
fn side_atoms(side: &ModeSide, which: &str) -> Result<Vec<SourceAtom>, ToolError> {
    let g = side.final_geometry;
    if side.frequencies.elements != g.elements || g.elements.len() != g.xyz_angstrom.len() {
        return Err(ToolError::refused(format!(
            "the {which} job's frequencies and final geometry are not the same atom sequence; its modes cannot be placed on its geometry"
        )));
    }
    Ok(g.elements
        .iter()
        .zip(&g.xyz_angstrom)
        .map(|(e, p)| SourceAtom { element: e.clone(), x_ang: p[0], y_ang: p[1], z_ang: p[2] })
        .collect())
}

/// Compare `first`'s mode with `second`'s over `atoms` (all if `None`). See the module docs.
pub fn compare_modes(first: ModeSide, second: ModeSide, atoms: Option<&[usize]>) -> Result<ModeComparison, ToolError> {
    let (v1, f1) = mode_column(first.frequencies, first.mode_index)?;
    let (v2, f2) = mode_column(second.frequencies, second.mode_index)?;
    let (a1, a2) = (side_atoms(&first, "first")?, side_atoms(&second, "second")?);
    let (m1, m2) = (side_masses(&first, "first")?, side_masses(&second, "second")?);
    check_mass_weighted_orthogonality(first.frequencies, first.mode_index, m1, "first")?;
    check_mass_weighted_orthogonality(second.frequencies, second.mode_index, m2, "second")?;
    let idx = compared_indices(&a1, &a2, atoms)?;
    if idx.len() > GEOMETRY_MAX_ATOMS {
        return Err(ToolError::refused(format!("{} atoms compared, above the cap of {GEOMETRY_MAX_ATOMS}", idx.len())));
    }
    let pos = |src: &[SourceAtom]| -> Vec<V3> { idx.iter().map(|&i| [src[i].x_ang, src[i].y_ang, src[i].z_ang]).collect() };
    let fit: Superposition = superpose(&pos(&a2), &pos(&a1)).map_err(|e| match e {
        SuperposeError::PostCondition(_) => ToolError::App(AppError::Internal(e.to_string())),
        other => ToolError::refused(other.to_string()),
    })?;
    let (u1, u2) = (mass_weighted(&v1, m1), mass_weighted(&v2, m2));
    let on = |u: &[V3]| -> f64 { idx.iter().map(|&i| dot(u[i], u[i])).sum::<f64>() / u.iter().map(|x| dot(*x, *x)).sum::<f64>() };
    let (on1, on2) = (on(&u1), on(&u2));
    let (abs_cos, abs_cos_withheld) = if !fit.rotation_determined {
        (None, Some(format!("the alignment's rotation is not determined: {}", fit.undetermined_reason.clone().unwrap_or_default())))
    } else {
        let (mut d, mut n1, mut n2) = (0.0, 0.0, 0.0);
        for &i in &idx {
            // √m is a per-atom scalar, so it commutes with the rotation.
            let r2 = fit.rotate(u2[i]);
            d += dot(u1[i], r2);
            n1 += dot(u1[i], u1[i]);
            n2 += dot(r2, r2);
        }
        if n1 < MODE_ON_ATOMS_MIN || n2 < MODE_ON_ATOMS_MIN {
            (None, Some("a mode has no displacement on the compared atoms".to_string()))
        } else {
            (Some((d / (n1.sqrt() * n2.sqrt())).abs().min(1.0)), None)
        }
    };
    Ok(ModeComparison {
        atom_count: idx.len(),
        rmsd_ang: fit.rmsd_ang,
        rotation_determined: fit.rotation_determined,
        abs_cos,
        abs_cos_withheld,
        modes: [
            ModeOnAtoms { mode_index: first.mode_index, frequency_cm1: f1, share_on_atoms: on1 },
            ModeOnAtoms { mode_index: second.mode_index, frequency_cm1: f2, share_on_atoms: on2 },
        ],
    })
}

// ----- the tool: the database read under the lock, the `.hess` read after it -----

/// One job as `get_mode` reads it under the lock: its stored frequencies and final geometry, its
/// directory and its input (for [`outside_hess_frame`]).
#[derive(Debug, Clone)]
pub struct ModeJob {
    pub source: String,
    pub frequencies: FrequenciesJson,
    pub final_geometry: FinalGeometry,
    pub job_dir: Option<String>,
    pub input: String,
}

/// A `job:<id>` source with parsed normal modes, read from the database (the caller holds the lock).
pub fn mode_job_conn(conn: &rusqlite::Connection, source: &str) -> Result<ModeJob, ToolError> {
    if source.len() > super::geometry::SOURCE_MAX_BYTES {
        return Err(ToolError::refused(format!("the source reference is longer than {} bytes", super::geometry::SOURCE_MAX_BYTES)));
    }
    let id = match crate::mcp::resolve::SourceRef::parse(source).map_err(ToolError::refused)? {
        crate::mcp::resolve::SourceRef::Job { id } => id,
        _ => return Err(ToolError::refused(format!("{}: get_mode reads a job:<id> source, the job whose Freq gave the modes", super::echo(source)))),
    };
    let job = crate::commands::jobs::get_job_conn(conn, &id).map_err(ToolError::from_app)?;
    if !job.status.is_terminal_success() {
        return Err(ToolError::refused(format!(
            "{}: the job has not ended in success (status {}), so it has no normal modes",
            super::echo(source),
            job.status.as_str()
        )));
    }
    let results = crate::results::read_job_results(conn, &id)
        .map_err(ToolError::App)?
        .ok_or_else(|| ToolError::refused(format!("{}: the job has no parsed results", super::echo(source))))?;
    let frequencies = results
        .frequencies
        .ok_or_else(|| ToolError::refused(format!("{}: the job's results hold no normal modes (no frequency calculation)", super::echo(source))))?;
    Ok(ModeJob {
        source: source.to_string(),
        frequencies,
        final_geometry: results.final_geometry,
        job_dir: job.job_dir,
        input: job.input_content,
    })
}

/// The job's `.hess` `$atoms` masses, read **without** the lock from `<job_dir>/input.hess` (the
/// size-capped reader, `HessFile::masses_for`). `Ok(None)`: no `.hess` (the cosine is then refused by
/// name); a file whose masses do not check is refused with the reader's reason.
pub fn hess_masses(job: &ModeJob) -> Result<Option<Vec<f64>>, ToolError> {
    let Some(dir) = &job.job_dir else { return Ok(None) };
    let path = std::path::Path::new(dir).join("input.hess");
    if !path.exists() {
        return Ok(None);
    }
    crate::parse::hess::HessFile::from_path(&path)
        .and_then(|h| h.masses_for(&job.frequencies.elements))
        .map(Some)
        .map_err(|e| ToolError::refused(format!("{}: its .hess masses do not check: {e}", super::echo(&job.source))))
}

/// `compare_to`'s arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct CompareTo {
    pub source: String,
    pub mode_index: usize,
    pub atoms: Option<Vec<usize>>,
}

/// `compare_to`'s answer, with the second source named.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompareToView {
    pub source: String,
    #[serde(flatten)]
    pub comparison: ModeComparison,
}

/// `get_mode`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetModeView {
    pub source: String,
    #[serde(flatten)]
    pub mode: ModeView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare_to: Option<CompareToView>,
}

/// One compared job, read: the job and its masses (`None`: no `.hess`).
pub struct ReadModeJob {
    pub job: ModeJob,
    pub masses: Option<Vec<f64>>,
}

fn side_of(r: &ReadModeJob, mode_index: usize) -> ModeSide<'_> {
    ModeSide { frequencies: &r.job.frequencies, final_geometry: &r.job.final_geometry, mode_index, masses: r.masses.as_deref() }
}

/// `get_mode` over jobs already read ([`mode_job_conn`] under the lock, [`hess_masses`] after it).
/// Pure. `compare` is the second job with its `compare_to` arguments; both jobs are refused when
/// [`outside_hess_frame`] names them.
pub fn get_mode_of(
    first: &ReadModeJob,
    mode_index: usize,
    groups: Option<&[Vec<usize>]>,
    include_vector: bool,
    compare: Option<(&ReadModeJob, &CompareTo)>,
) -> Result<GetModeView, ToolError> {
    let mode = mode_view(&first.job.frequencies, mode_index, groups, include_vector)?;
    let compare_to = match compare {
        None => None,
        Some((second, args)) => {
            for job in [&first.job, &second.job] {
                if let Some(why) = outside_hess_frame(&job.input) {
                    return Err(ToolError::refused(format!("{}: {why}; compare_to is refused", super::echo(&job.source))));
                }
            }
            let comparison = compare_modes(side_of(first, mode_index), side_of(second, args.mode_index), args.atoms.as_deref())?;
            Some(CompareToView { source: args.source.clone(), comparison })
        }
    };
    let view = GetModeView { source: first.job.source.clone(), mode, compare_to };
    super::within_cap(view, super::RESULT_CAP_BYTES)
}
