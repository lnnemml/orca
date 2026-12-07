//! Unweighted superposition of one point set on another by index (ADR-027 W1-M amendment, item 2):
//! the core `compare_geometry` and `get_mode`'s `compare_to` share. Pure, no new dependency.
//!
//! **Method.** Horn's closed form (J. Opt. Soc. Am. A 4, 629, 1987): both sets are centred on their
//! centroids, the 4×4 symmetric matrix `N` is built from the cross-covariance `S = Σ pᵢ qᵢᵀ`, and the
//! unit eigenvector of its largest eigenvalue `λ₁` is the quaternion of the rotation that maps the
//! mobile set onto the target. A unit quaternion gives a **proper** rotation (det R = +1) by
//! construction, so there is no reflection to correct: a mirror image is not superposed onto its
//! original (`superpose_tests::a_mirror_image_is_not_superposed`). The eigenvector comes from a
//! cyclic Jacobi diagonalisation, which is exact to round-off for a symmetric matrix.
//!
//! **The RMSD** is served as recomputed from the applied transform. The closed form
//! `√(max(0, Σ|p|² + Σ|q|² − 2λ₁) / n)` is the post-condition's second opinion.
//!
//! **Post-conditions (rule #9)**, each an internal error, never a served value:
//! - `RᵀR = I` element-wise within [`ROTATION_TOL`], and `det R = +1` within [`ROTATION_TOL`];
//! - the recomputed RMSD equals the closed form within [`RMSD_TOL_ANG`] **plus the closed form's own
//!   round-off floor** `√(64 ε (Σ|p|² + Σ|q|²) / n)`, `p` and `q` centred on each structure's own
//!   centroid and the sum over both ([`checked_rmsd`]). The floor is there because the closed form
//!   subtracts two numbers of size `Σ|p|²`: for an exact copy of a 20-atom molecule it is ≈ 5e-8 Å
//!   by cancellation alone, above 1e-8, while a wrong rotation is off by tenths of an Å.
//!
//! **Determined or not.** The RMSD is always given. The rotation is `rotation_determined: false`,
//! with the reason, when it is not unique: fewer than 3 points, a collinear mobile or target set
//! (every point within [`COLLINEAR_ANG`] of the line through the two farthest-apart points), or a top
//! eigenvalue within [`DEGENERATE_REL`] of the second (relative to `Σ|p|² + Σ|q|²`).

use super::geometry::COINCIDENT_ANG;

pub type V3 = [f64; 3];
pub type M3 = [[f64; 3]; 3];

/// `RᵀR = I` and `det R = 1` hold within this, element-wise.
pub const ROTATION_TOL: f64 = 1e-9;
/// The recomputed RMSD equals the closed form within this, Å, above the closed form's round-off floor.
pub const RMSD_TOL_ANG: f64 = 1e-8;
/// A set is collinear when every point lies within this of the line through its two farthest-apart
/// points, Å. The app's coordinate tolerance ([`COINCIDENT_ANG`]): a set that close to a line has no
/// direction about it.
pub const COLLINEAR_ANG: f64 = COINCIDENT_ANG;
/// The top eigenvalue is degenerate when the gap to the second is below this fraction of
/// `Σ|p|² + Σ|q|²` (the scale of `N`'s entries).
pub const DEGENERATE_REL: f64 = 1e-9;

/// The superposition of a mobile set onto a target set: `x' = R (x − c_mobile) + c_target`.
#[derive(Debug, Clone, PartialEq)]
pub struct Superposition {
    /// The proper rotation applied to the mobile set (row-major).
    pub rotation: M3,
    pub mobile_centroid_ang: V3,
    pub target_centroid_ang: V3,
    /// Recomputed from the applied transform, Å.
    pub rmsd_ang: f64,
    pub rotation_determined: bool,
    /// Why the rotation is not unique; `None` when it is.
    pub undetermined_reason: Option<String>,
}

impl Superposition {
    /// A mobile point carried onto the target's frame.
    pub fn apply(&self, p: V3) -> V3 {
        add(mat_vec(&self.rotation, sub(p, self.mobile_centroid_ang)), self.target_centroid_ang)
    }

    /// A displacement vector (a normal-mode component) rotated into the target's frame. A translation
    /// does not act on a displacement.
    pub fn rotate(&self, v: V3) -> V3 {
        mat_vec(&self.rotation, v)
    }
}

/// Why no superposition was computed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SuperposeError {
    #[error("the two sets have {mobile} and {target} points; a superposition pairs them by index")]
    LengthMismatch { mobile: usize, target: usize },
    #[error("there are no points to superpose")]
    Empty,
    #[error("point {index} has a coordinate that is not a finite number")]
    NonFinite { index: usize },
    /// A rule-#9 post-condition failed: an internal error, never served.
    #[error("superposition post-condition failed: {0}")]
    PostCondition(String),
}

pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(crate) fn mat_vec(m: &M3, v: V3) -> V3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

pub(crate) fn det3(m: &M3) -> f64 {
    dot(m[0], cross(m[1], m[2]))
}

fn centroid(points: &[V3]) -> V3 {
    let n = points.len() as f64;
    let s = points.iter().fold([0.0; 3], |acc, p| add(acc, *p));
    [s[0] / n, s[1] / n, s[2] / n]
}

/// Eigenvalues (descending) and the matching unit eigenvectors (columns of the returned matrix, in
/// the same order) of a symmetric 4×4 matrix, by cyclic Jacobi rotations.
fn symmetric_eigen4(mut a: [[f64; 4]; 4]) -> ([f64; 4], [[f64; 4]; 4]) {
    let mut v = [[0.0; 4]; 4];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    let total: f64 = a.iter().flatten().map(|x| x * x).sum();
    for _sweep in 0..100 {
        let off: f64 = (0..4).flat_map(|p| ((p + 1)..4).map(move |q| (p, q))).map(|(p, q)| a[p][q] * a[p][q]).sum();
        // Converged once the off-diagonal part is round-off relative to the whole matrix.
        if off <= 1e-34 * total {
            break;
        }
        for p in 0..4 {
            for q in (p + 1)..4 {
                if a[p][q] == 0.0 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                // The smaller root of t² + 2θt − 1 = 0 (`f64::signum(0.0)` is 1, so θ = 0 gives t = 1).
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for k in 0..4 {
                    let (akp, akq) = (a[k][p], a[k][q]);
                    a[k][p] = c * akp - s * akq;
                    a[k][q] = s * akp + c * akq;
                }
                for k in 0..4 {
                    let (apk, aqk) = (a[p][k], a[q][k]);
                    a[p][k] = c * apk - s * aqk;
                    a[q][k] = s * apk + c * aqk;
                }
                for row in v.iter_mut() {
                    let (vkp, vkq) = (row[p], row[q]);
                    row[p] = c * vkp - s * vkq;
                    row[q] = s * vkp + c * vkq;
                }
            }
        }
    }
    let mut order = [0usize, 1, 2, 3];
    order.sort_by(|&i, &j| a[j][j].total_cmp(&a[i][i]));
    let values = order.map(|i| a[i][i]);
    let mut vectors = [[0.0; 4]; 4];
    for (col, &i) in order.iter().enumerate() {
        for (r, row) in vectors.iter_mut().enumerate() {
            row[col] = v[r][i];
        }
    }
    (values, vectors)
}

/// The rotation matrix of the unit quaternion `(q0, q1, q2, q3)` (`q0` the scalar part).
fn rotation_of_quaternion(q: [f64; 4]) -> M3 {
    let [w, x, y, z] = q;
    [
        [w * w + x * x - y * y - z * z, 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), w * w - x * x + y * y - z * z, 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), w * w - x * x - y * y + z * z],
    ]
}

/// The post-condition on a rotation: `RᵀR = I` and `det R = +1`, each within [`ROTATION_TOL`].
pub fn check_rotation(r: &M3) -> Result<(), SuperposeError> {
    for i in 0..3 {
        for j in 0..3 {
            let rtr: f64 = (0..3).map(|k| r[k][i] * r[k][j]).sum();
            let want = if i == j { 1.0 } else { 0.0 };
            if (rtr - want).abs() > ROTATION_TOL || !rtr.is_finite() {
                return Err(SuperposeError::PostCondition(format!("RᵀR[{i}][{j}] = {rtr}, not {want}")));
            }
        }
    }
    let det = det3(r);
    if (det - 1.0).abs() > ROTATION_TOL {
        return Err(SuperposeError::PostCondition(format!("det R = {det}, not +1 (an improper rotation)")));
    }
    Ok(())
}

/// Whether every point of a centred set lies within [`COLLINEAR_ANG`] of the line through the
/// centroid along its farthest point (for a collinear set that line holds every point).
fn collinear(centred: &[V3]) -> bool {
    let Some(far) = centred.iter().copied().max_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b))) else { return true };
    let len = dot(far, far).sqrt();
    if len < COLLINEAR_ANG {
        return true;
    }
    let u = [far[0] / len, far[1] / len, far[2] / len];
    centred.iter().all(|p| {
        let c = cross(*p, u);
        dot(c, c).sqrt() < COLLINEAR_ANG
    })
}

/// The RMSD post-condition: the RMSD of `rotation` applied to the **centred** sets `p` (mobile) and
/// `q` (target) equals the closed form `√(max(0, Σ|p|² + Σ|q|² − 2λ₁) / n)` within [`RMSD_TOL_ANG`]
/// plus the closed form's round-off floor `√(64 ε (Σ|p|² + Σ|q|²) / n)` — both sums over the centred
/// coordinates of both structures. Returns the applied-transform RMSD, the served value. The floor is
/// ≈ 1.2e-7 × rms(Å); a rotation 0.01 rad off the optimum fails it
/// (`superpose_tests::a_rotation_off_by_0_01_rad_fails_the_rmsd_post_condition`).
pub(crate) fn checked_rmsd(p: &[V3], q: &[V3], rotation: &M3, top_eigenvalue: f64) -> Result<f64, SuperposeError> {
    let n = p.len() as f64;
    let e0: f64 = p.iter().chain(q).map(|x| dot(*x, *x)).sum();
    let closed = ((e0 - 2.0 * top_eigenvalue) / n).max(0.0).sqrt();
    let applied_sq: f64 = p
        .iter()
        .zip(q)
        .map(|(pi, qi)| {
            let d = sub(mat_vec(rotation, *pi), *qi);
            dot(d, d)
        })
        .sum::<f64>()
        / n;
    let rmsd_ang = applied_sq.sqrt();
    let floor = (64.0 * f64::EPSILON * e0 / n).sqrt();
    if !rmsd_ang.is_finite() || (rmsd_ang - closed).abs() > RMSD_TOL_ANG + floor {
        return Err(SuperposeError::PostCondition(format!(
            "the RMSD of the applied transform, {rmsd_ang:.9} Å, is not the closed form's {closed:.9} Å (Δ {:.2e}, allowed {:.2e})",
            (rmsd_ang - closed).abs(),
            RMSD_TOL_ANG + floor
        )));
    }
    Ok(rmsd_ang)
}

/// The centred sets and the top eigenvalue of Horn's matrix, for [`checked_rmsd`]'s test.
#[cfg(test)]
pub(crate) fn centred_and_top_eigenvalue(mobile: &[V3], target: &[V3]) -> (Vec<V3>, Vec<V3>, f64) {
    let (cm, ct) = (centroid(mobile), centroid(target));
    let p: Vec<V3> = mobile.iter().map(|x| sub(*x, cm)).collect();
    let q: Vec<V3> = target.iter().map(|x| sub(*x, ct)).collect();
    let mut s = [[0.0; 3]; 3];
    for (pi, qi) in p.iter().zip(&q) {
        for a in 0..3 {
            for b in 0..3 {
                s[a][b] += pi[a] * qi[b];
            }
        }
    }
    let (values, _) = symmetric_eigen4(horn_matrix(&s));
    (p, q, values[0])
}

/// Horn's 4×4 symmetric matrix of the cross-covariance `S[a][b] = Σ p_a q_b`.
fn horn_matrix(s: &M3) -> [[f64; 4]; 4] {
    let [[sxx, sxy, sxz], [syx, syy, syz], [szx, szy, szz]] = *s;
    [
        [sxx + syy + szz, syz - szy, szx - sxz, sxy - syx],
        [syz - szy, sxx - syy - szz, sxy + syx, szx + sxz],
        [szx - sxz, sxy + syx, -sxx + syy - szz, syz + szy],
        [sxy - syx, szx + sxz, syz + szy, -sxx - syy + szz],
    ]
}

/// Superpose `mobile` onto `target` (paired by index). See the module docs.
pub fn superpose(mobile: &[V3], target: &[V3]) -> Result<Superposition, SuperposeError> {
    if mobile.len() != target.len() {
        return Err(SuperposeError::LengthMismatch { mobile: mobile.len(), target: target.len() });
    }
    if mobile.is_empty() {
        return Err(SuperposeError::Empty);
    }
    for (index, p) in mobile.iter().chain(target).enumerate() {
        if !p.iter().all(|c| c.is_finite()) {
            return Err(SuperposeError::NonFinite { index: index % mobile.len() });
        }
    }
    let n = mobile.len();
    let (cm, ct) = (centroid(mobile), centroid(target));
    let p: Vec<V3> = mobile.iter().map(|x| sub(*x, cm)).collect();
    let q: Vec<V3> = target.iter().map(|x| sub(*x, ct)).collect();

    // S[a][b] = Σ p_a q_b.
    let mut s = [[0.0; 3]; 3];
    for (pi, qi) in p.iter().zip(&q) {
        for a in 0..3 {
            for b in 0..3 {
                s[a][b] += pi[a] * qi[b];
            }
        }
    }
    let (values, vectors) = symmetric_eigen4(horn_matrix(&s));
    let quat = [vectors[0][0], vectors[1][0], vectors[2][0], vectors[3][0]];
    let qnorm = quat.iter().map(|c| c * c).sum::<f64>().sqrt();
    let quat = quat.map(|c| c / qnorm);
    let rotation = rotation_of_quaternion(quat);
    check_rotation(&rotation)?;

    let e0: f64 = p.iter().chain(&q).map(|x| dot(*x, *x)).sum();
    let rmsd_ang = checked_rmsd(&p, &q, &rotation, values[0])?;

    let undetermined_reason = if n < 3 {
        Some(format!("{n} atoms: a rotation needs at least 3 that are not collinear"))
    } else if collinear(&p) || collinear(&q) {
        Some("the atoms are collinear: the rotation about their line is not determined".to_string())
    } else if values[0] - values[1] < DEGENERATE_REL * e0.max(f64::MIN_POSITIVE) {
        Some("the top eigenvalue is degenerate: more than one rotation fits equally well".to_string())
    } else {
        None
    };
    Ok(Superposition {
        rotation,
        mobile_centroid_ang: cm,
        target_centroid_ang: ct,
        rmsd_ang,
        rotation_determined: undetermined_reason.is_none(),
        undetermined_reason,
    })
}
