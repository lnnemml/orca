//! The core of `compare_geometry` (ADR-027 W1-M amendment, item 2): two geometries of the same atoms,
//! compared as measurements, not verdicts. Pure over two atom lists (Å, rule #11 — the source readers
//! converted at their boundary); [`compare_geometry`] reads the two sources and calls
//! [`compare_atoms`].
//!
//! - **Atoms compared.** Without `atoms`: the same count and element sequence, else refused naming the
//!   first mismatch. With `atoms` (0-based, distinct, in range in both): the elements at those indices
//!   agree in order. No permutation search.
//! - **Superposition** of `b` onto `a` over the compared atoms ([`superpose`]): `rmsd_ang` and
//!   `rotation_determined`.
//! - **`max_abs_distance_delta_ang`** over every compared pair, alignment-free, with the pair attaining it.
//! - **Perception:** a pair is bonded iff `d < 1.2 (r_i + r_j)`, r from
//!   [`perception_radius_angstrom`]. A pair with an s-block end ([`is_cation_element`]) goes to the
//!   cation-contact lists, not the bond lists. A pair with an element absent from the table is
//!   skipped and counted (`unperceived_pair_count`).
//! - **Lists:** each ordered by |Δd| descending (then by index), at most [`CHANGE_LIST_MAX`] entries,
//!   with its full `_count`; the distances and the threshold rounded to 4 decimals.
//! - **Refusals:** more than [`GEOMETRY_MAX_ATOMS`] compared atoms; a non-finite coordinate or two
//!   coincident atoms in either source, through `measure`'s own checks ([`measure_atoms`]).

use serde::Serialize;

use super::geometry::{irc_end_of, measure_atoms, IrcEndView, Measured, GEOMETRY_MAX_ATOMS};
use super::superpose::{superpose, SuperposeError, V3};
use super::{echo, ToolError};
use crate::error::AppError;
use crate::mcp::classify::SourceAtom;
use crate::parse::elements::{is_cation_element, perception_radius_angstrom};

/// Bonded iff the distance is below this multiple of the radius sum (the sidecar's and the scene's).
pub const PERCEPTION_FACTOR: f64 = 1.2;
/// Each changed-pair list holds at most this many entries.
pub const CHANGE_LIST_MAX: usize = 50;

/// One changed pair. `distance_a_ang` is the pair's distance in source `a`, `distance_b_ang` in `b`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairChange {
    pub atom_a_index: usize,
    pub atom_b_index: usize,
    pub distance_a_ang: f64,
    pub distance_b_ang: f64,
    pub threshold_ang: f64,
}

/// The core's answer; `compare_geometry` adds the two source references.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    pub atom_count: usize,
    pub rmsd_ang: f64,
    pub rotation_determined: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation_undetermined_reason: Option<String>,
    /// `None` with fewer than two compared atoms.
    pub max_abs_distance_delta_ang: Option<f64>,
    pub pair_indices: Option<[usize; 2]>,
    pub bonds_formed: Vec<PairChange>,
    pub bonds_formed_count: usize,
    pub bonds_broken: Vec<PairChange>,
    pub bonds_broken_count: usize,
    pub cation_contacts_formed: Vec<PairChange>,
    pub cation_contacts_formed_count: usize,
    pub cation_contacts_broken: Vec<PairChange>,
    pub cation_contacts_broken_count: usize,
    pub unperceived_pair_count: usize,
}

fn round4(x: f64) -> f64 {
    (x * 1e4).round() / 1e4
}

/// The compared indices: all, or `atoms` checked against both sources. Refused by name.
pub fn compared_indices(a: &[SourceAtom], b: &[SourceAtom], atoms: Option<&[usize]>) -> Result<Vec<usize>, ToolError> {
    let Some(atoms) = atoms else {
        if a.len() != b.len() {
            return Err(ToolError::refused(format!(
                "a has {} atoms and b has {}; give `atoms` (0-based indices present in both) to compare a common part",
                a.len(),
                b.len()
            )));
        }
        if let Some(i) = (0..a.len()).find(|&i| a[i].element != b[i].element) {
            return Err(ToolError::refused(format!(
                "the element sequences differ first at atom {i}: {} in a, {} in b; give `atoms` to compare atoms whose elements agree",
                echo(&a[i].element),
                echo(&b[i].element)
            )));
        }
        return Ok((0..a.len()).collect());
    };
    if atoms.is_empty() {
        return Err(ToolError::refused("`atoms` is empty; give at least one 0-based index, or leave it out to compare all"));
    }
    if atoms.len() > GEOMETRY_MAX_ATOMS {
        return Err(ToolError::refused(format!("`atoms` has {} indices, above the cap of {GEOMETRY_MAX_ATOMS}", atoms.len())));
    }
    for (n, &i) in atoms.iter().enumerate() {
        if i >= a.len() || i >= b.len() {
            return Err(ToolError::refused(format!(
                "atom index {i} is out of range: a has {} atoms and b has {} (0-based)",
                a.len(),
                b.len()
            )));
        }
        if atoms[..n].contains(&i) {
            return Err(ToolError::refused(format!("atom index {i} is given twice in `atoms`")));
        }
        if a[i].element != b[i].element {
            return Err(ToolError::refused(format!(
                "atom {i} is {} in a and {} in b; the compared atoms must have the same elements",
                echo(&a[i].element),
                echo(&b[i].element)
            )));
        }
    }
    Ok(atoms.to_vec())
}

/// The distance between two atoms of a source through `measure`'s refusals.
fn distance(atoms: &[SourceAtom], i: usize, j: usize, which: &str) -> Result<f64, ToolError> {
    match measure_atoms(atoms, &[i, j]) {
        Ok(Measured::Distance { distance_ang }) => Ok(distance_ang),
        Ok(other) => Err(ToolError::App(AppError::Internal(format!("a two-index measurement gave {other:?}")))),
        Err(refusal) => Err(ToolError::refused(format!("source {which}: {refusal}"))),
    }
}

/// A list ordered by |Δd| descending (then by indices), cut to [`CHANGE_LIST_MAX`], with its full count.
fn finish(mut list: Vec<(f64, PairChange)>) -> (Vec<PairChange>, usize) {
    let count = list.len();
    list.sort_by(|x, y| {
        y.0.total_cmp(&x.0).then(x.1.atom_a_index.cmp(&y.1.atom_a_index)).then(x.1.atom_b_index.cmp(&y.1.atom_b_index))
    });
    (list.into_iter().take(CHANGE_LIST_MAX).map(|(_, c)| c).collect(), count)
}

/// Compare `b` with `a` over the compared atoms. See the module docs.
pub fn compare_atoms(a: &[SourceAtom], b: &[SourceAtom], atoms: Option<&[usize]>) -> Result<Comparison, ToolError> {
    let idx = compared_indices(a, b, atoms)?;
    if idx.len() > GEOMETRY_MAX_ATOMS {
        return Err(ToolError::refused(format!(
            "{} atoms compared, above compare_geometry's cap of {GEOMETRY_MAX_ATOMS}; give `atoms` to compare fewer",
            idx.len()
        )));
    }
    for (which, src) in [("a", a), ("b", b)] {
        for &i in &idx {
            let p = &src[i];
            if ![p.x_ang, p.y_ang, p.z_ang].iter().all(|c| c.is_finite()) {
                return Err(ToolError::refused(format!(
                    "source {which}: {}",
                    super::geometry::MeasureRefusal::NonFiniteCoordinate { index: i }
                )));
            }
        }
    }
    let pos = |src: &[SourceAtom]| -> Vec<V3> { idx.iter().map(|&i| [src[i].x_ang, src[i].y_ang, src[i].z_ang]).collect() };
    let fit = superpose(&pos(b), &pos(a)).map_err(|e| match e {
        SuperposeError::PostCondition(_) => ToolError::App(AppError::Internal(e.to_string())),
        other => ToolError::refused(other.to_string()),
    })?;

    let mut max_delta: Option<(f64, [usize; 2])> = None;
    let (mut formed, mut broken, mut c_formed, mut c_broken) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut unperceived = 0usize;
    for (n, &i) in idx.iter().enumerate() {
        for &j in &idx[n + 1..] {
            let (da, db) = (distance(a, i, j, "a")?, distance(b, i, j, "b")?);
            let delta = (db - da).abs();
            if max_delta.is_none_or(|(m, _)| delta > m) {
                max_delta = Some((delta, [i, j]));
            }
            let (ei, ej) = (&a[i].element, &a[j].element);
            let (Some(ri), Some(rj)) = (perception_radius_angstrom(ei), perception_radius_angstrom(ej)) else {
                unperceived += 1;
                continue;
            };
            let threshold = PERCEPTION_FACTOR * (ri + rj);
            let (bonded_a, bonded_b) = (da < threshold, db < threshold);
            if bonded_a == bonded_b {
                continue;
            }
            let entry = PairChange {
                atom_a_index: i,
                atom_b_index: j,
                distance_a_ang: round4(da),
                distance_b_ang: round4(db),
                threshold_ang: round4(threshold),
            };
            let cation = is_cation_element(ei) || is_cation_element(ej);
            match (cation, bonded_b) {
                (false, true) => formed.push((delta, entry)),
                (false, false) => broken.push((delta, entry)),
                (true, true) => c_formed.push((delta, entry)),
                (true, false) => c_broken.push((delta, entry)),
            }
        }
    }
    let (bonds_formed, bonds_formed_count) = finish(formed);
    let (bonds_broken, bonds_broken_count) = finish(broken);
    let (cation_contacts_formed, cation_contacts_formed_count) = finish(c_formed);
    let (cation_contacts_broken, cation_contacts_broken_count) = finish(c_broken);
    Ok(Comparison {
        atom_count: idx.len(),
        rmsd_ang: fit.rmsd_ang,
        rotation_determined: fit.rotation_determined,
        rotation_undetermined_reason: fit.undetermined_reason,
        max_abs_distance_delta_ang: max_delta.map(|(d, _)| d),
        pair_indices: max_delta.map(|(_, p)| p),
        bonds_formed,
        bonds_formed_count,
        bonds_broken,
        bonds_broken_count,
        cation_contacts_formed,
        cation_contacts_formed_count,
        cation_contacts_broken,
        cation_contacts_broken_count,
        unperceived_pair_count: unperceived,
    })
}

/// `compare_geometry`'s answer: the two references and the comparison.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompareView {
    pub a: String,
    pub b: String,
    /// For an IRC end as `a` / `b`: its direction, ORCA's verdict and the end's detail, or why it is
    /// absent, as `get_geometry`'s `irc_end` (ADR-029 §2a, §5). Absent for every other source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub a_irc_end: Option<IrcEndView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b_irc_end: Option<IrcEndView>,
    #[serde(flatten)]
    pub comparison: Comparison,
}

/// `compare_geometry`: `a` and `b` read by the same resolver as `get_geometry` (Å by construction,
/// rule #11; a job source only after success), **without** `get_geometry`'s whole-source cap, then
/// [`compare_atoms`], whose cap counts compared atoms (amendment rev. 1). The caller holds the lock
/// (the resolver reads a job's bounded files for `scan:` / `neb:` / `goat:` sources, as `measure` does).
pub fn compare_geometry(conn: &rusqlite::Connection, a: &str, b: &str, atoms: Option<&[usize]>) -> Result<CompareView, ToolError> {
    if let Some(at) = atoms {
        if at.len() > GEOMETRY_MAX_ATOMS {
            return Err(ToolError::refused(format!("`atoms` has {} indices, above the cap of {GEOMETRY_MAX_ATOMS}", at.len())));
        }
    }
    let (ra, sa) = super::geometry::read_source(conn, a)?;
    let (rb, sb) = super::geometry::read_source(conn, b)?;
    let comparison = compare_atoms(&sa.atoms, &sb.atoms, atoms)?;
    let (a_irc_end, b_irc_end) = (irc_end_of(conn, &ra, &sa)?, irc_end_of(conn, &rb, &sb)?);
    let view = CompareView { a: a.to_string(), b: b.to_string(), a_irc_end, b_irc_end, comparison };
    super::within_cap(view, super::RESULT_CAP_BYTES)
}
