//! Reader for the solvated CLUSTER of an ORCA SOLVATOR job (`%solvator` block) — **display
//! only** (W1-S). The cluster is the input solute followed by the solvent molecules SOLVATOR
//! added. It is not a result and not a source geometry for another job: whether it becomes one is
//! a design fork deferred to ADR-029. Nothing here touches the DB.
//!
//! # Two sources, two unit systems (rule #11)
//! - `input.solvator.xyz` — the file SOLVATOR announces ("Final structured saved to"), an xmol
//!   xyz, **Å**. Read with the shared [`XyzFile`] tokenizer; its comment line is not interpreted
//!   (its format is unmeasured).
//! - the LAST `$Geometry` of `input.property.txt` — **Bohr** (the unit literal), converted to Å
//!   by the property reader at its boundary. The only source in the SOLVATOR job dirs that exist
//!   today: the `.xyz` was not collected before `input.solvator*.xyz` joined `ARTIFACT_PATTERNS`.
//!
//! The `.xyz` is preferred when present. Whether the two hold the same coordinates is
//! **UNDETERMINED** — no job dir has both files (`wiki/orca/solvator.md`). The chosen source is
//! returned with the cluster, so the display can say which one it shows.
//!
//! # Post-condition (rule #9, in our terms)
//! The first N rows (N = the input `* xyz` atom count) are the solute, in input order — measured
//! on all 12 local SOLVATOR jobs. With the default settings they equal the input after Bohr→Å to
//! ≤ 4 × 10⁻⁸ Å (11 jobs); with `FIXSOLUTE FALSE` SOLVATOR moves the solute (job 979d5669: up to
//! 1.13 Å per atom). So, after conversion:
//! 1. the cluster has at least N atoms and every row is a known element;
//! 2. the first N elements equal the input's, in order — else [`ParseError::SolutePrefixMismatch`];
//! 3. the solute's interatomic distances vs the input go through the `mo` reader's ratio
//!    classifier. The ~1.889× / 0.529× Bohr↔Å signature is a loud
//!    [`ParseError::GeometryUnitError`]. `Pass` passes. `Mismatch` passes only when the median
//!    distance ratio is in the classifier's same-unit band (|median − 1| ≤ 0.08) or no pair
//!    qualifies for the median — that is a MOVED solute (SOLVATOR moves it under
//!    `FIXSOLUTE FALSE`: job 979d5669, median 0.998, max per-atom Δ 1.13 Å), reported as
//!    `solute_max_delta_angstrom`, never rejected. A median outside the band is a uniform scale
//!    error (e.g. a double conversion, ×3.57) → [`ParseError::SoluteScaleMismatch`];
//! 4. every SOLVENT row's nearest-neighbour distance (over the whole cluster) divided by the sum
//!    of the two atoms' covalent radii (Cordero 2008, `elements::covalent_radius_angstrom`) lies
//!    in [0.6, 1.3] — else [`ParseError::SolventBondLengths`]. Measured over the solvent rows of
//!    all 12 local jobs: 0.857–1.036 correct, 1.620–1.958 with the Bohr→Å conversion skipped,
//!    0.454–0.548 for a spurious ×0.529 (the W1-S verifier, over a wider row set: 0.830–1.036 and
//!    1.569–1.958). Rows whose element (or whose neighbour's) is not in the main-group table
//!    are skipped. This is the guard for a solute too small for check 3 — a one-atom solute (a
//!    solvated ion) has no interatomic pair.
//!
//! # Rule #5
//! Both files are small and read whole under their readers' size caps (`.property.txt` 16 MB,
//! `.xyz` 64 MB). `output.out` is never read.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::elements::{covalent_radius_angstrom, z_of};
use super::mo::{classify_geometry, median_distance_ratio, within_same_unit_band, GeometryVerdict};
use super::property::PropertyFile;
use super::units::Angstrom;
use super::xyz::XyzFile;
use super::{ParseError, ReferenceGeometry};

/// The cluster file SOLVATOR writes (`output.out`: "Final structured saved to input.solvator.xyz").
/// Exactly this name — `input.solvator.solventbuild.xyz`, the other `input.solvator*.xyz` the
/// artifact pattern brings down, is a different file whose content is unread (UNDETERMINED).
pub const SOLVATOR_XYZ: &str = "input.solvator.xyz";
/// The structured property file; its last `$Geometry` holds the cluster (Bohr).
pub const PROPERTY_TXT: &str = "input.property.txt";

/// Which file the cluster was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClusterSource {
    /// `input.solvator.xyz` (Å).
    SolvatorXyz,
    /// The last `$Geometry` of `input.property.txt` (Bohr → Å).
    PropertyTxt,
}

/// One cluster row as it leaves its source reader: the length is already an [`Angstrom`], so the
/// Bohr/Å choice is made at the reader boundary, once, by type.
#[derive(Debug, Clone)]
pub struct ClusterAtom {
    pub element: String,
    pub xyz: [Angstrom; 3],
}

/// The verified cluster, in Å — what the job page displays. Rows `0..solute_atoms` are the solute
/// (input order), the rest the solvent SOLVATOR added (not split into molecules here).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolvatorCluster {
    pub source: ClusterSource,
    pub elements: Vec<String>,
    pub xyz_angstrom: Vec<[f64; 3]>,
    /// N — the input `* xyz` atom count; the first N rows.
    pub solute_atoms: usize,
    /// Total − N.
    pub solvent_atoms: usize,
    /// The largest per-atom displacement (Euclidean, Å) of the solute rows from the input `* xyz`,
    /// in the file's own frame. Reported, never a rejection threshold.
    pub solute_max_delta_angstrom: f64,
}

/// The cluster file in `dir`, preferring `input.solvator.xyz` over `input.property.txt`.
/// `None` when neither exists (absent-is-normal: a job that has not produced it yet).
pub fn find_cluster_file(dir: &Path) -> Option<(ClusterSource, PathBuf)> {
    let xyz = dir.join(SOLVATOR_XYZ);
    if xyz.is_file() {
        return Some((ClusterSource::SolvatorXyz, xyz));
    }
    let prop = dir.join(PROPERTY_TXT);
    if prop.is_file() {
        return Some((ClusterSource::PropertyTxt, prop));
    }
    None
}

/// Read the cluster from `path` (as found by [`find_cluster_file`]) and run the post-condition
/// against the input solute `reference`.
pub fn read_cluster(
    source: ClusterSource,
    path: &Path,
    reference: &ReferenceGeometry,
) -> Result<SolvatorCluster, ParseError> {
    let atoms = match source {
        ClusterSource::SolvatorXyz => atoms_from_xyz(path)?,
        ClusterSource::PropertyTxt => atoms_from_property(path)?,
    };
    verify_cluster(source, atoms, reference)
}

/// `input.solvator.xyz` → rows. Å by the xyz format, so [`Angstrom::from_angstrom`]. Exactly one
/// frame is expected; a multi-frame file is refused (which frame is the cluster would be a guess).
fn atoms_from_xyz(path: &Path) -> Result<Vec<ClusterAtom>, ParseError> {
    let frames = XyzFile::from_path(path)?.frames_witness();
    let count = frames.len();
    let mut frames = frames.into_iter();
    let (Some((elements, coords, _energy)), None) = (frames.next(), frames.next()) else {
        return Err(ParseError::Malformed {
            field: SOLVATOR_XYZ.into(),
            detail: format!("expected exactly one frame, found {count}"),
        });
    };
    Ok(elements
        .into_iter()
        .zip(coords)
        .map(|(element, c)| ClusterAtom {
            element,
            xyz: c.map(Angstrom::from_angstrom),
        })
        .collect())
}

/// The last `$Geometry` of `input.property.txt` → rows. The property reader converts Bohr → Å by
/// the unit literal at its own boundary; its `GeomAtom` already carries [`Angstrom`].
fn atoms_from_property(path: &Path) -> Result<Vec<ClusterAtom>, ParseError> {
    let geometry = PropertyFile::from_path(path)?.last_geometry_witness()?;
    Ok(geometry
        .atoms
        .into_iter()
        .map(|a| ClusterAtom { element: a.element, xyz: a.xyz })
        .collect())
}

/// The post-condition (module docs, checks 1–3), then the display struct.
pub fn verify_cluster(
    source: ClusterSource,
    atoms: Vec<ClusterAtom>,
    reference: &ReferenceGeometry,
) -> Result<SolvatorCluster, ParseError> {
    let n = reference.z.len();
    if n == 0 || reference.xyz_angstrom.len() != n {
        return Err(ParseError::MissingField("the input `* xyz` solute (reference)".into()));
    }
    // 1. at least the solute, every row a known element.
    if atoms.len() < n {
        return Err(ParseError::LengthMismatch {
            field: "SOLVATOR cluster (needs at least the input solute's atoms)".into(),
            expected: n,
            got: atoms.len(),
        });
    }
    let mut z = Vec::with_capacity(atoms.len());
    for (i, a) in atoms.iter().enumerate() {
        z.push(z_of(&a.element).ok_or_else(|| ParseError::Malformed {
            field: "SOLVATOR cluster element".into(),
            detail: format!("row {i}: unknown element symbol {:?}", a.element),
        })?);
    }

    // 2. the solute prefix is the input solute, element for element, in order.
    if let Some(index) = (0..n).find(|&i| z[i] != reference.z[i]) {
        return Err(ParseError::SolutePrefixMismatch {
            index,
            expected: reference.z[index],
            got: z[index],
        });
    }

    // 3. the Bohr↔Å ratio signature over the solute's interatomic distances (the `mo` classifier).
    let coords: Vec<[f64; 3]> = atoms.iter().map(|a| a.xyz.map(Angstrom::angstrom)).collect();
    let mut pairs: Vec<(f64, f64)> = Vec::with_capacity(n * n.saturating_sub(1) / 2);
    for i in 0..n {
        for j in (i + 1)..n {
            let r = &reference.xyz_angstrom;
            pairs.push((dist(coords[i], coords[j]), dist(r[i], r[j])));
        }
    }
    match classify_geometry(&pairs) {
        GeometryVerdict::UnitError { ratio } => return Err(ParseError::GeometryUnitError { ratio }),
        GeometryVerdict::Pass => {}
        // A moved solute (median ≈ 1) is reported below, not rejected; any other uniform scale is
        // an error. No qualifying pair → no median → check 4 is the guard.
        GeometryVerdict::Mismatch { .. } => {
            if let Some(median_ratio) = median_distance_ratio(&pairs) {
                if !within_same_unit_band(median_ratio) {
                    return Err(ParseError::SoluteScaleMismatch { median_ratio });
                }
            }
        }
    }

    // 4. the solvent rows' nearest-neighbour distances against covalent-radius sums.
    check_solvent_rows(&atoms, &coords, n)?;

    let solute_max_delta_angstrom = (0..n)
        .map(|i| dist(coords[i], reference.xyz_angstrom[i]))
        .fold(0.0_f64, f64::max);
    let total = atoms.len();
    Ok(SolvatorCluster {
        source,
        elements: atoms.into_iter().map(|a| a.element).collect(),
        xyz_angstrom: coords,
        solute_atoms: n,
        solvent_atoms: total - n,
        solute_max_delta_angstrom,
    })
}

/// Lower / upper bound of a solvent row's nearest-neighbour distance over its covalent-radius sum
/// (check 4). Measured 0.86–1.04 on real clusters; a skipped Bohr→Å gives 1.62–1.96, a spurious
/// ×0.529 0.45–0.55.
const SOLVENT_NN_RATIO_MIN: f64 = 0.6;
const SOLVENT_NN_RATIO_MAX: f64 = 1.3;

/// Check 4 (module docs): each solvent row `i ≥ n` whose element has a covalent radius — its
/// nearest neighbour over the WHOLE cluster, the distance divided by the two radii's sum, must lie
/// in [`SOLVENT_NN_RATIO_MIN`, `SOLVENT_NN_RATIO_MAX`]. Skipped when either element is not in the
/// table.
fn check_solvent_rows(atoms: &[ClusterAtom], coords: &[[f64; 3]], n: usize) -> Result<(), ParseError> {
    for i in n..atoms.len() {
        let Some(ri) = covalent_radius_angstrom(&atoms[i].element) else { continue };
        let nearest = (0..atoms.len())
            .filter(|&j| j != i)
            .map(|j| (j, dist(coords[i], coords[j])))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((j, d)) = nearest else { continue };
        let Some(rj) = covalent_radius_angstrom(&atoms[j].element) else { continue };
        let ratio = d / (ri + rj);
        if !(SOLVENT_NN_RATIO_MIN..=SOLVENT_NN_RATIO_MAX).contains(&ratio) {
            return Err(ParseError::SolventBondLengths {
                row: i,
                element: atoms[i].element.clone(),
                ratio,
            });
        }
    }
    Ok(())
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests;
