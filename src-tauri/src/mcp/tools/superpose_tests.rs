//! The superposition core (ADR-027 W1-M amendment, item 2): an exact copy, a mirror image, a real
//! pair matched against numpy, the degenerate sets and the rotation post-condition.

use super::superpose::{centred_and_top_eigenvalue, check_rotation, checked_rmsd, mat_vec, superpose, SuperposeError, M3, V3};
use crate::parse::xyz::XyzFile;

const GOAT_108: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/goat/26716472/input.finalensemble.xyz"));

/// Member `k` of the 108-member GOAT fixture (27 atoms), Å.
pub(super) fn goat_member(k: usize) -> Vec<V3> {
    XyzFile::parse(GOAT_108).unwrap().frames_witness().swap_remove(k).1
}

fn rz(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
}
fn ry(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
}
fn rx(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]
}
fn mul(a: &M3, b: &M3) -> M3 {
    let mut m = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

/// `Rz(0.3) · Ry(−1.1) · Rx(2.0)`, the rotation `kabsch_ref` used (see the numpy test).
pub(super) fn test_rotation() -> M3 {
    mul(&mul(&rz(0.3), &ry(-1.1)), &rx(2.0))
}

pub(super) fn moved(points: &[V3], r: &M3, shift: V3) -> Vec<V3> {
    points.iter().map(|p| { let q = mat_vec(r, *p); [q[0] + shift[0], q[1] + shift[1], q[2] + shift[2]] }).collect()
}

fn max_abs_diff(a: &M3, b: &M3) -> f64 {
    (0..3).flat_map(|i| (0..3).map(move |j| (i, j))).map(|(i, j)| (a[i][j] - b[i][j]).abs()).fold(0.0, f64::max)
}

fn transpose(m: &M3) -> M3 {
    [[m[0][0], m[1][0], m[2][0]], [m[0][1], m[1][1], m[2][1]], [m[0][2], m[1][2], m[2][2]]]
}

/// A rotated and translated copy superposes with RMSD 0 and the inverse rotation recovered.
/// NEGATIVE CONTROL (`ctl:superpose_translation`): drop the centring (use the raw coordinates for
/// `p` and `q`) → the RMSD is the shift's size, red.
#[test]
fn a_rotated_and_translated_copy_superposes_to_zero() {
    let target = goat_member(0);
    let r0 = test_rotation();
    let mobile = moved(&target, &r0, [3.5, -1.25, 7.0]);
    let s = superpose(&mobile, &target).unwrap();
    assert!(s.rmsd_ang < 1e-9, "[ctl:superpose_translation] RMSD {:.3e} Å", s.rmsd_ang);
    assert!(max_abs_diff(&s.rotation, &transpose(&r0)) < 1e-9, "R is the inverse of the applied rotation");
    assert!(s.rotation_determined, "{:?}", s.undetermined_reason);
    for (m, t) in mobile.iter().zip(&target) {
        let back = s.apply(*m);
        assert!((0..3).all(|c| (back[c] - t[c]).abs() < 1e-9), "every atom lands on its partner");
    }
}

/// A mirror image (x → −x) of a chiral 27-atom structure is not superposed onto it: the rotation is
/// proper (det +1) and the RMSD stays large. NEGATIVE CONTROL (`ctl:superpose_reflection`): negate
/// the rotation after the eigenvector step (`R → −R`, an improper map) → the post-condition refuses,
/// red here.
#[test]
fn a_mirror_image_is_not_superposed() {
    let target = goat_member(0);
    let mirror: Vec<V3> = target.iter().map(|p| [-p[0], p[1], p[2]]).collect();
    let s = superpose(&mirror, &target).expect("[ctl:superpose_reflection] a proper rotation is found");
    assert!((super::superpose::det3(&s.rotation) - 1.0).abs() < 1e-9);
    assert!(s.rmsd_ang > 0.1, "a mirror image is not the same structure: RMSD {:.4} Å", s.rmsd_ang);
}

/// A real pair, matched against numpy: GOAT member 107 (rotated by [`test_rotation`] and moved by
/// (3.5, −1.25, 7.0) Å) onto member 0 of the same ensemble. Reference values from
/// `sidecar/probes/hess_frame_kabsch.py::kabsch` (numpy 2 SVD, the reflection-guarded Kabsch), run
/// with the sidecar venv on 2026-12-06; the RMSD there is recomputed as `|R p − q|` (the probe's own
/// printed RMSD uses `Rᵀ` and reads 4.336 Å for this pair — correct only for R ≈ I, its use).
#[test]
fn a_real_pair_matches_numpy() {
    let target = goat_member(0);
    let mobile = moved(&goat_member(107), &test_rotation(), [3.5, -1.25, 7.0]);
    let s = superpose(&mobile, &target).unwrap();
    let numpy_r: M3 = [
        [0.433336926123703, 0.134046819544469, 0.891207360061436],
        [-0.651198676520744, -0.637041723976407, 0.412453786030387],
        [0.623024391300447, -0.759084509184044, -0.188762591001308],
    ];
    let numpy_t: V3 = [-7.587572237432432, -1.404283289360619, -1.808102869022464];
    assert!(max_abs_diff(&s.rotation, &numpy_r) < 1e-9, "R = {:?}", s.rotation);
    assert!((s.rmsd_ang - 1.953234961625).abs() < 1e-9, "RMSD {:.12}", s.rmsd_ang);
    let t = s.apply([0.0; 3]);
    assert!((0..3).all(|c| (t[c] - numpy_t[c]).abs() < 1e-9), "t = {t:?}");
    // The same pair unrotated gives the same RMSD (members 0 and 107 are already aligned by GOAT).
    let plain = superpose(&goat_member(107), &target).unwrap();
    assert!((plain.rmsd_ang - 1.953234961625).abs() < 1e-9);
}

/// Fewer than 3 atoms, a collinear set and a symmetric top are given an RMSD with the rotation
/// flagged undetermined.
#[test]
fn degenerate_sets_get_an_rmsd_without_a_rotation() {
    let two = [[0.0, 0.0, 0.0], [1.5, 0.0, 0.0]];
    let s = superpose(&two, &[[0.0, 0.0, 0.0], [0.0, 1.6, 0.0]]).unwrap();
    assert!(!s.rotation_determined && (s.rmsd_ang - 0.05).abs() < 1e-12, "{s:?}");
    let line: Vec<V3> = (0..4).map(|i| [i as f64 * 1.2, 0.0, 0.0]).collect();
    let tilted: Vec<V3> = (0..4).map(|i| [0.0, i as f64 * 0.9, i as f64 * 0.9]).collect();
    let s = superpose(&line, &tilted).unwrap();
    assert!(!s.rotation_determined && s.undetermined_reason.as_deref().unwrap().contains("collinear"), "{s:?}");
    assert!(s.rmsd_ang.is_finite());
    let s = superpose(&goat_member(0)[..3], &goat_member(1)[..3]).unwrap();
    assert!(s.rotation_determined, "three non-collinear atoms determine a rotation");
}

/// The rotation post-condition refuses an improper and a non-orthogonal matrix.
#[test]
fn the_rotation_check_refuses_an_improper_or_skewed_matrix() {
    let reflection: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];
    assert!(matches!(check_rotation(&reflection), Err(SuperposeError::PostCondition(m)) if m.contains("improper")));
    let skewed: M3 = [[1.0, 1e-6, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    assert!(check_rotation(&skewed).is_err());
    assert!(check_rotation(&test_rotation()).is_ok());
}

#[test]
fn mismatched_empty_or_non_finite_sets_are_refused() {
    assert!(matches!(superpose(&[[0.0; 3]], &[]), Err(SuperposeError::LengthMismatch { mobile: 1, target: 0 })));
    assert!(matches!(superpose(&[], &[]), Err(SuperposeError::Empty)));
    let bad = [[0.0, 0.0, 0.0], [f64::NAN, 0.0, 0.0], [0.0, 1.0, 0.0]];
    assert!(matches!(superpose(&bad, &bad), Err(SuperposeError::NonFinite { index: 1 })));
}

/// Inside the margin: on the real pair, the optimal rotation passes the RMSD post-condition and the
/// same rotation 0.01 rad off (about z) fails it — the floor (≈ 1.2e-7 × rms) cannot hide it. Also an
/// exact copy, where the floor matters most. NEGATIVE CONTROL (`ctl:superpose_margin`): perturb R by
/// 0.01 rad inside `superpose`, before the post-condition → `a_real_pair_matches_numpy` red with the
/// post-condition's message.
#[test]
fn a_rotation_off_by_0_01_rad_fails_the_rmsd_post_condition() {
    for (mobile, target) in [
        (moved(&goat_member(107), &test_rotation(), [3.5, -1.25, 7.0]), goat_member(0)),
        (moved(&goat_member(0), &test_rotation(), [1.0, 2.0, 3.0]), goat_member(0)),
    ] {
        let s = superpose(&mobile, &target).unwrap();
        let (p, q, top) = centred_and_top_eigenvalue(&mobile, &target);
        assert!(checked_rmsd(&p, &q, &s.rotation, top).is_ok());
        let off = mul(&rz(0.01), &s.rotation);
        assert!(matches!(checked_rmsd(&p, &q, &off, top), Err(SuperposeError::PostCondition(_))), "0.01 rad passed");
    }
}
