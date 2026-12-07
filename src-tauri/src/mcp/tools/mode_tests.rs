//! The `get_mode` core (ADR-027 W1-M amendment, item 3) on the real saddle `.hess` (19 atoms, one
//! imaginary mode at index 6, measured −33.66 cm⁻¹): the column layout, the refusals, the shares, the
//! mass-weighted comparison (F1 re-decided, amendment rev. 1) and its orthogonality post-condition.

use serde_json::json;

use super::mode::{
    check_mass_weighted_orthogonality, compare_modes, imaginary_mode_indices, mode_view, outside_hess_frame, ModeSide,
    ATOM_SHARES_MAX, ATOM_SHARE_FLOOR,
};
use super::superpose::{mat_vec, M3, V3};
use super::superpose_tests::test_rotation;
use super::test_support::{assert_fits, unitless_numeric_keys};
use super::ToolError;
use crate::parse::elements::z_of;
use crate::parse::hess::HessFile;
use crate::parse::{derived_identity_ids, identity_map_for, ReferenceGeometry};
use crate::results::{FinalGeometry, FrequenciesJson};

pub(crate) const SADDLE_HESS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hess_saddle.hess"));
const SADDLE_XYZ: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hess_saddle.xyz"));

/// The saddle's final geometry (the `.xyz` the `.hess` verifies against), Å.
pub(crate) fn saddle_geometry() -> FinalGeometry {
    let (mut elements, mut xyz_angstrom) = (Vec::new(), Vec::new());
    for line in SADDLE_XYZ.lines().skip(2) {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() >= 4 {
            elements.push(t[0].to_string());
            xyz_angstrom.push([t[1].parse().unwrap(), t[2].parse().unwrap(), t[3].parse().unwrap()]);
        }
    }
    FinalGeometry { elements, xyz_angstrom }
}

/// The saddle's frequencies as `results.rs` stores them: the verified `.hess` reader, then the same
/// fields `ParsedResults` takes.
pub(crate) fn saddle_frequencies() -> FrequenciesJson {
    let g = saddle_geometry();
    let r = ReferenceGeometry {
        z: g.elements.iter().map(|e| z_of(e).unwrap()).collect(),
        xyz_angstrom: g.xyz_angstrom.clone(),
        ids: derived_identity_ids(g.elements.len()),
    };
    let h = HessFile::parse(SADDLE_HESS).verify(&r, &identity_map_for(&r)).unwrap();
    let f = h.frequencies().unwrap();
    let modes = h.normal_modes().unwrap();
    FrequenciesJson {
        elements: h.atoms().unwrap().iter().map(|a| a.element.clone()).collect(),
        frequencies_cm: f.values_cm,
        imaginary_count: f.imaginary_count,
        zero_count: f.zero_count,
        is_linear: f.is_linear,
        ir_intensity_km_mol: h.ir_spectrum().unwrap().iter().map(|r| r.intensity_km_mol).collect(),
        n_modes: modes.n,
        normal_modes: modes.into_row_major(),
        temperature_k: None,
        scale_factor: None,
        unknown_sections: Vec::new(),
    }
}

fn refusal<T: std::fmt::Debug>(r: Result<T, ToolError>) -> String {
    match r {
        Err(ToolError::Refused(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The imaginary mode is index 6, the index into the frequency list with its six trans/rot zeros,
/// and its vector is column 6 of the row-major matrix: atom 0's displacement is the `.hess` file's
/// `$normal_modes` rows 0–2 of column 6, read off the fixture. NEGATIVE CONTROL (`ctl:mode_index`):
/// read column `mode_index + 6` (the index counted without the zero modes, shifted) → red.
#[test]
fn mode_6_is_the_imaginary_mode_and_column_6_of_the_matrix() {
    let f = saddle_frequencies();
    assert_eq!(imaginary_mode_indices(&f), vec![6]);
    let v = mode_view(&f, 6, None, true).unwrap();
    assert!((v.frequency_cm1 - (-33.6608873883281419)).abs() < 1e-9, "[ctl:mode_index] {}", v.frequency_cm1);
    let atom0 = v.displacement.as_ref().unwrap()[0];
    assert_eq!(atom0, [0.10246, 0.060051, -0.116563], "[ctl:mode_index] the file's column 6, rows 0–2, at 6 decimals");
    assert_eq!(v.atom_count, 19);
}

#[test]
fn imaginary_indices_list_the_most_negative_first() {
    let mut f = saddle_frequencies();
    f.frequencies_cm[9] = -120.0;
    f.frequencies_cm[7] = -120.0;
    assert_eq!(imaginary_mode_indices(&f), vec![7, 9, 6], "ties in index order, as get_results sorts");
}

/// A zero (trans/rot) mode, an index past the end, a matrix of the wrong size and a mode that is not
/// normalised are refused.
#[test]
fn zero_modes_bad_indices_and_unnormalised_modes_are_refused() {
    let f = saddle_frequencies();
    for k in 0..6 {
        assert!(refusal(mode_view(&f, k, None, false)).contains("frequency 0"), "mode {k}");
    }
    assert!(refusal(mode_view(&f, 57, None, false)).contains("out of range"));
    let mut short = f.clone();
    short.normal_modes.pop();
    assert!(refusal(mode_view(&short, 6, None, false)).contains("do not check"));
    let mut wrong_n = f.clone();
    wrong_n.elements.pop();
    assert!(refusal(mode_view(&wrong_n, 6, None, false)).contains("do not check"));
    let mut scaled = f.clone();
    let n = scaled.n_modes;
    for r in 0..n {
        scaled.normal_modes[r * n + 6] *= 1.01;
    }
    assert!(refusal(mode_view(&scaled, 6, None, false)).contains("squared norm"));
}

/// The listed shares are at least the floor, the largest first, and with `omitted_share` they sum to
/// 1; overlapping groups each get their own share, in the order given.
#[test]
fn shares_sum_to_one_and_groups_may_overlap() {
    let f = saddle_frequencies();
    let groups = vec![(0..19).collect::<Vec<usize>>(), vec![0, 1, 2], vec![2, 3]];
    let v = mode_view(&f, 6, Some(&groups), false).unwrap();
    assert!(v.displacement.is_none());
    assert!(v.atom_shares.len() <= ATOM_SHARES_MAX && v.atom_shares.iter().all(|s| s.share >= ATOM_SHARE_FLOOR));
    assert!(v.atom_shares.windows(2).all(|w| w[0].share >= w[1].share));
    let listed: f64 = v.atom_shares.iter().map(|s| s.share).sum();
    assert!((listed + v.omitted_share - 1.0).abs() < 1e-12);
    assert!((v.group_shares[0].share - 1.0).abs() < 1e-12, "the whole molecule carries all of it");
    let share = |i: usize| v.atom_shares.iter().find(|s| s.atom_index == i).map_or(0.0, |s| s.share);
    assert_eq!(v.group_shares.iter().map(|g| g.group_index).collect::<Vec<_>>(), vec![0, 1, 2]);
    assert!(v.group_shares[2].share >= share(2) + share(3) - 1e-12);
    let json = serde_json::to_value(&v).unwrap();
    assert_eq!(unitless_numeric_keys(&json, &["share", "omitted_share"]), Vec::<String>::new());
}

#[test]
fn bad_groups_are_refused() {
    let f = saddle_frequencies();
    let many: Vec<Vec<usize>> = (0..21).map(|i| vec![i % 19]).collect();
    assert!(refusal(mode_view(&f, 6, Some(&many), false)).contains("21 groups"));
    assert!(refusal(mode_view(&f, 6, Some(&[vec![0, 19]]), false)).contains("atom index 19 is out of range"));
    assert!(refusal(mode_view(&f, 6, Some(&[vec![4, 4]]), false)).contains("given twice"));
    assert!(refusal(mode_view(&f, 6, Some(&[vec![]]), false)).contains("empty"));
}

fn rotate_all(points: &[[f64; 3]], r: &M3, shift: V3) -> Vec<[f64; 3]> {
    points.iter().map(|p| { let q = mat_vec(r, *p); [q[0] + shift[0], q[1] + shift[1], q[2] + shift[2]] }).collect()
}

/// The saddle's `.hess` `$atoms` masses, read as `get_mode` reads them at call time.
fn saddle_masses(f: &FrequenciesJson) -> Vec<f64> {
    HessFile::parse(SADDLE_HESS).masses_for(&f.elements).unwrap()
}

fn side<'a>(f: &'a FrequenciesJson, g: &'a FinalGeometry, mode_index: usize, m: &'a [f64]) -> ModeSide<'a> {
    ModeSide { frequencies: f, final_geometry: g, mode_index, masses: Some(m) }
}

/// The saddle job rotated rigidly (geometry and every mode vector by the same R) and moved.
fn rotated_copy(f: &FrequenciesJson, g: &FinalGeometry) -> (FrequenciesJson, FinalGeometry) {
    let r = test_rotation();
    let g2 = FinalGeometry { elements: g.elements.clone(), xyz_angstrom: rotate_all(&g.xyz_angstrom, &r, [4.0, -2.0, 0.5]) };
    let mut f2 = f.clone();
    let n = f.n_modes;
    for k in 0..n {
        for a in 0..n / 3 {
            let v = [0, 1, 2].map(|c| f.normal_modes[(3 * a + c) * n + k]);
            let w = mat_vec(&r, v);
            for c in 0..3 {
                f2.normal_modes[(3 * a + c) * n + k] = w[c];
            }
        }
    }
    (f2, g2)
}

/// A rotated copy of the same job: the same mode gives |cos| 1, and another mode of the same job
/// gives ≈ 0 — mass-weighted modes are orthogonal (raw Cartesian they are not: 0.239 for modes 6/7).
/// NEGATIVE CONTROLS: skip rotating the second vector (`ctl:mode_rotation`) → |cos| for the same mode
/// is not 1, red; drop the √m weighting in the cosine (`ctl:mode_mass_weighting`) → modes 6/7 read
/// 0.239, red.
#[test]
fn a_mode_matches_itself_on_a_rotated_copy() {
    let (f, g) = (saddle_frequencies(), saddle_geometry());
    let m = saddle_masses(&f);
    let (f2, g2) = rotated_copy(&f, &g);
    let first = side(&f, &g, 6, &m);
    let same = compare_modes(first, side(&f2, &g2, 6, &m), None).unwrap();
    assert!(same.rmsd_ang < 1e-9 && same.rotation_determined);
    let cos = same.abs_cos.unwrap();
    assert!((cos - 1.0).abs() < 1e-9, "[ctl:mode_rotation] |cos| = {cos}");
    assert_eq!(same.modes.iter().map(|m| m.share_on_atoms).collect::<Vec<_>>(), vec![1.0, 1.0]);
    let other = compare_modes(first, side(&f2, &g2, 7, &m), None).unwrap().abs_cos.unwrap();
    let unrotated = compare_modes(first, side(&f, &g, 7, &m), None).unwrap().abs_cos.unwrap();
    assert!(other < 1e-6 && unrotated < 1e-6, "[ctl:mode_mass_weighting] modes 6/7: {other} (rotated), {unrotated}");
    let json = serde_json::to_value(&same).unwrap();
    assert_eq!(unitless_numeric_keys(&json, &["abs_cos", "share_on_atoms"]), Vec::<String>::new());
}

/// The post-condition: with the real masses every vibrational mode is orthogonal to the others
/// (worst |cos| far below 1e-6); unit masses (the raw Cartesian metric) or permuted masses are
/// refused. NEGATIVE CONTROL (`ctl:mode_orthogonality`): skip
/// `check_mass_weighted_orthogonality` in `compare_modes` → unit masses are served, red.
#[test]
fn unit_or_permuted_masses_fail_the_orthogonality_post_condition() {
    let (f, g) = (saddle_frequencies(), saddle_geometry());
    let m = saddle_masses(&f);
    let mut worst = 0.0_f64;
    for k in 6..57 {
        worst = worst.max(check_mass_weighted_orthogonality(&f, k, &m, "first").unwrap());
    }
    assert!(worst < 1e-10, "measured worst mass-weighted |cos| {worst:.2e}");
    let ones = vec![1.0; 19];
    let why = refusal(compare_modes(side(&f, &g, 6, &ones), side(&f, &g, 6, &ones), None));
    assert!(why.contains("not orthogonal") && why.contains("mass-weighted"), "[ctl:mode_orthogonality] {why}");
    let mut permuted = m.clone();
    permuted.rotate_left(1);
    assert!(refusal(compare_modes(side(&f, &g, 6, &permuted), side(&f, &g, 6, &m), None)).contains("first job's mode 6 is not orthogonal"));
}

/// No `.hess` masses, masses that do not check, and a job with one vibrational mode are refused.
#[test]
fn missing_bad_masses_or_one_vibrational_mode_are_refused() {
    let (f, g) = (saddle_frequencies(), saddle_geometry());
    let m = saddle_masses(&f);
    let none = ModeSide { frequencies: &f, final_geometry: &g, mode_index: 6, masses: None };
    assert!(refusal(compare_modes(side(&f, &g, 6, &m), none, None)).contains("second job has no .hess masses"));
    assert!(refusal(compare_modes(side(&f, &g, 6, &m[..18]), side(&f, &g, 6, &m), None)).contains("18 masses for 19 atoms"));
    let mut neg = m.clone();
    neg[3] = -1.0;
    assert!(refusal(compare_modes(side(&f, &g, 6, &neg), side(&f, &g, 6, &m), None)).contains("finite and > 0"));
    // A diatomic with five zero modes and one stretch.
    let mut modes = vec![0.0; 36];
    let s = std::f64::consts::FRAC_1_SQRT_2;
    modes[2 * 6 + 5] = s;
    modes[5 * 6 + 5] = -s;
    let fd = FrequenciesJson {
        elements: vec!["H".into(), "H".into()],
        frequencies_cm: vec![0.0, 0.0, 0.0, 0.0, 0.0, 4400.0],
        imaginary_count: 0,
        zero_count: 5,
        is_linear: true,
        ir_intensity_km_mol: vec![0.0; 6],
        n_modes: 6,
        normal_modes: modes,
        temperature_k: None,
        scale_factor: None,
        unknown_sections: Vec::new(),
    };
    let gd = FinalGeometry { elements: fd.elements.clone(), xyz_angstrom: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.74]] };
    let md = [1.008, 1.008];
    assert!(refusal(compare_modes(side(&fd, &gd, 5, &md), side(&fd, &gd, 5, &md), None)).contains("fewer than two vibrational modes"));
}

/// Over a subset the cosine and each mode's `share_on_atoms` — mass-weighted, like the cosine (V3)
/// — are reported; two atoms leave the rotation undetermined and the cosine is withheld.
#[test]
fn a_subset_reports_its_share_and_an_undetermined_rotation_withholds_the_cosine() {
    let (f, g) = (saddle_frequencies(), saddle_geometry());
    let m = saddle_masses(&f);
    let (f2, g2) = rotated_copy(&f, &g);
    let first = side(&f, &g, 6, &m);
    let second = side(&f2, &g2, 6, &m);
    let subset = [0, 1, 2, 3, 4];
    let part = compare_modes(first, second, Some(&subset)).unwrap();
    let v = mode_view(&f, 6, None, true).unwrap().displacement.unwrap();
    let weighted = |i: usize| m[i] * v[i].iter().map(|c| c * c).sum::<f64>();
    let expected = subset.iter().map(|&i| weighted(i)).sum::<f64>() / (0..19).map(weighted).sum::<f64>();
    assert!((part.modes[0].share_on_atoms - expected).abs() < 1e-5, "{} vs {expected}", part.modes[0].share_on_atoms);
    let cartesian = mode_view(&f, 6, Some(&[subset.to_vec()]), false).unwrap().group_shares[0].share;
    assert!((part.modes[0].share_on_atoms - cartesian).abs() > 1e-3, "the mass-weighted share is not the Cartesian one");
    assert!((part.abs_cos.unwrap() - 1.0).abs() < 1e-9);
    let two = compare_modes(first, second, Some(&[0, 1])).unwrap();
    assert!(!two.rotation_determined && two.abs_cos.is_none());
    assert!(two.abs_cos_withheld.unwrap().contains("not determined"));
}

/// A job whose frequencies are not in its final geometry's element order is refused, and so is a
/// second job whose element sequence differs.
#[test]
fn element_order_mismatches_are_refused() {
    let (f, g) = (saddle_frequencies(), saddle_geometry());
    let m = saddle_masses(&f);
    let mut g_bad = g.clone();
    g_bad.elements.swap(0, 18);
    let first = side(&f, &g, 6, &m);
    let why = refusal(compare_modes(first, side(&f, &g_bad, 6, &m), None));
    assert!(why.contains("second job's frequencies and final geometry"), "{why}");
    let mut f_other = f.clone();
    f_other.elements.swap(0, 18);
    let why = refusal(compare_modes(first, side(&f_other, &g_bad, 6, &m), None));
    assert!(why.contains("differ first at atom 0"), "{why}");
}

/// Inputs outside the measured `.hess` frame, by their own tokens: any NEB variant, and `UseSym` as a
/// case-insensitive whole token on any line outside a `#` comment — no `%` block is parsed, so a nested
/// `end` cannot hide it. NEGATIVE CONTROL (`ctl:usesym_nested_end`): the Part A block-scoped scan (a `%`
/// block closed at its first `end`) → the nested-`end` case is missed, red.
#[test]
fn neb_and_usesym_inputs_are_named() {
    assert!(outside_hess_frame("%sym\n  sub\n  end\n  UseSym true\nend\n").is_some(), "[ctl:usesym_nested_end]");
    assert!(outside_hess_frame("! r2SCAN-3c NEB-TS\n* xyz 0 1\n*\n").unwrap().contains("NEB"));
    assert!(outside_hess_frame("! B3LYP def2-SVP Opt Freq usesym\n").unwrap().contains("UseSym"));
    assert!(outside_hess_frame("! B3LYP Opt Freq\n%sym UseSym true end\n").is_some());
    assert!(outside_hess_frame("! B3LYP Opt Freq\n%sym\n  USESYM true\nend\n").is_some());
    assert_eq!(outside_hess_frame("! B3LYP Opt Freq # UseSym next time\n%sym # UseSym\nend\n* xyz 0 1\nC 0 0 0\n*\n"), None);
    assert_eq!(outside_hess_frame("! B3LYP Opt Freq NoUseSym\n"), None, "a whole token, not a substring");
    assert_eq!(outside_hess_frame("! r2SCAN-3c Opt Freq\n%pal nprocs 4 end\n* xyz 0 1\nC 0 0 0\n*\n"), None);
}

/// The worst case at 600 atoms: one mode spread evenly (every atom over the share floor, so 100
/// shares listed), 20 groups, the vector, and a comparison, inside the result cap.
#[test]
fn the_largest_mode_result_fits_at_600_atoms() {
    let atoms = 600;
    let n = 3 * atoms;
    let mut normal_modes = vec![0.0; n * n];
    let mut frequencies_cm = vec![0.0; n];
    // Components of varied size and sign (each prints with 6 decimals), normalised.
    let raw: Vec<f64> = (0..n).map(|r| if r % 2 == 0 { 1.0 } else { -1.0 } * (0.5 + ((r * 7919) % 1000) as f64 / 1000.0)).collect();
    let norm = raw.iter().map(|x| x * x).sum::<f64>().sqrt();
    let u: Vec<f64> = raw.iter().map(|x| x / norm).collect();
    // A second vibrational mode, orthogonal to the first (equal masses, so in both metrics).
    let mut w: Vec<f64> = (0..n).map(|r| if r == 0 { 1.0 } else { 0.0 }).collect();
    let proj = u[0];
    for r in 0..n {
        w[r] -= proj * u[r];
    }
    let wn = w.iter().map(|x| x * x).sum::<f64>().sqrt();
    for r in 0..n {
        normal_modes[r * n + 6] = u[r];
        normal_modes[r * n + 7] = w[r] / wn;
    }
    frequencies_cm[6] = -1234.567891;
    frequencies_cm[7] = 345.678912;
    let f = FrequenciesJson {
        elements: vec!["C".to_string(); atoms],
        frequencies_cm,
        imaginary_count: 1,
        zero_count: 6,
        is_linear: false,
        ir_intensity_km_mol: vec![0.0; n],
        n_modes: n,
        normal_modes,
        temperature_k: None,
        scale_factor: None,
        unknown_sections: Vec::new(),
    };
    let g = FinalGeometry {
        elements: f.elements.clone(),
        xyz_angstrom: (0..atoms).map(|i| [(i % 10) as f64 * 1.537, ((i / 10) % 10) as f64 * 1.541, (i / 100) as f64 * 1.529]).collect(),
    };
    let m = vec![12.011; atoms];
    let groups: Vec<Vec<usize>> = (0..20).map(|g| (g * 30..g * 30 + 30).collect()).collect();
    let view = mode_view(&f, 6, Some(&groups), true).unwrap();
    assert_eq!(view.atom_shares.len(), ATOM_SHARES_MAX);
    let cmp = compare_modes(side(&f, &g, 6, &m), side(&f, &g, 6, &m), None).unwrap();
    assert_fits(
        &json!({ "source": "job:".to_string() + &"x".repeat(196), "mode": view, "compare_to": { "source": "job:".to_string() + &"y".repeat(196), "comparison": cmp } }),
        "get_mode at 600 atoms",
    );
}
