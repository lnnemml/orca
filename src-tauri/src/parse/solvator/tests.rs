//! W1-S — the SOLVATOR cluster reader. Real fixture: job b7bf6c4d (`tests/fixtures/solvator/`,
//! `input.inp` + `input.property.txt`, 27-atom solute + 4 × 12 DMF = 75 atoms, Bohr). The `.xyz`
//! fixture (`tests/fixtures/solvator_synthetic_xyz/input.solvator.xyz`) is **SYNTHETIC**: no real
//! `input.solvator.xyz` has been collected yet, so it is the same 75 property rows × 0.529177210903
//! written as an Å xyz. It exercises the xyz path and the source preference, not ORCA's format.

use super::*;
use crate::parse::units::Angstrom;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/solvator")
}

fn synthetic_xyz_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/solvator_synthetic_xyz")
}

/// The input solute (27 atoms, Å) — built with the same `input_reference` the command uses.
fn reference() -> ReferenceGeometry {
    let input = std::fs::read_to_string(fixture_dir().join("input.inp")).unwrap();
    crate::results::input_reference(&input).unwrap()
}

fn property_atoms() -> Vec<ClusterAtom> {
    atoms_from_property(&fixture_dir().join(PROPERTY_TXT)).unwrap()
}

/// A fresh empty temp dir (removed by the caller).
fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvator-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn property_txt_cluster_is_75_atoms_in_angstrom_with_the_solute_first() {
    let (source, path) = find_cluster_file(&fixture_dir()).unwrap();
    assert_eq!(source, ClusterSource::PropertyTxt, "the real dir has no input.solvator.xyz");
    let c = read_cluster(source, &path, &reference()).unwrap();
    assert_eq!(c.source, ClusterSource::PropertyTxt);
    assert_eq!(c.elements.len(), 75);
    assert_eq!(c.xyz_angstrom.len(), 75);
    assert_eq!((c.solute_atoms, c.solvent_atoms), (27, 48));
    // Rows 1–27 are the input solute in Å (measured 1.8e-8 Å; a missed conversion is metres off).
    assert!(c.solute_max_delta_angstrom < 1e-6, "solute Δ {}", c.solute_max_delta_angstrom);
    eprintln!("b7bf6c4d solute max |Δ| vs input = {:e} Å", c.solute_max_delta_angstrom);
    // The 48 solvent rows are four DMF (C3H7NO): 12 C, 28 H, 4 N, 4 O.
    let count = |e: &str| c.elements[27..].iter().filter(|x| *x == e).count();
    assert_eq!((count("C"), count("H"), count("N"), count("O")), (12, 28, 4, 4));
}

/// In-tree negative control for the Bohr→Å boundary: the same property rows re-expressed as if the
/// conversion had been skipped (the Bohr number taken as Å). The ratio classifier must name it a
/// UNIT error (~1.889×), not a moved solute.
#[test]
fn a_skipped_bohr_conversion_is_a_loud_unit_error() {
    let unconverted: Vec<ClusterAtom> = property_atoms()
        .into_iter()
        .map(|a| ClusterAtom {
            element: a.element,
            xyz: a.xyz.map(|v| Angstrom::from_angstrom(v.angstrom() / Angstrom::BOHR_TO_ANGSTROM)),
        })
        .collect();
    match verify_cluster(ClusterSource::PropertyTxt, unconverted, &reference()) {
        Err(ParseError::GeometryUnitError { ratio }) => {
            assert!((ratio - 1.0 / Angstrom::BOHR_TO_ANGSTROM).abs() < 1e-3, "ratio {ratio}")
        }
        other => panic!("expected GeometryUnitError, got {other:?}"),
    }
}

#[test]
fn synthetic_xyz_reads_the_same_cluster() {
    let (source, path) = find_cluster_file(&synthetic_xyz_dir()).unwrap();
    assert_eq!(source, ClusterSource::SolvatorXyz);
    let x = read_cluster(source, &path, &reference()).unwrap();
    let p = read_cluster(ClusterSource::PropertyTxt, &fixture_dir().join(PROPERTY_TXT), &reference())
        .unwrap();
    assert_eq!(x.source, ClusterSource::SolvatorXyz);
    assert_eq!(x.elements, p.elements);
    assert_eq!((x.solute_atoms, x.solvent_atoms), (27, 48));
    let max = x
        .xyz_angstrom
        .iter()
        .zip(&p.xyz_angstrom)
        .flat_map(|(a, b)| (0..3).map(move |k| (a[k] - b[k]).abs()))
        .fold(0.0_f64, f64::max);
    assert!(max < 1e-9, "synthetic xyz vs property: {max}");
}

/// Both files present → `input.solvator.xyz` wins. (Negative control: swap the two probes in
/// `find_cluster_file` and this goes red with `PropertyTxt`.)
#[test]
fn solvator_xyz_is_preferred_over_property_txt() {
    let d = temp_dir("both");
    std::fs::copy(fixture_dir().join(PROPERTY_TXT), d.join(PROPERTY_TXT)).unwrap();
    std::fs::copy(synthetic_xyz_dir().join(SOLVATOR_XYZ), d.join(SOLVATOR_XYZ)).unwrap();
    let found = find_cluster_file(&d);
    let read = found.as_ref().map(|(s, p)| read_cluster(*s, p, &reference()).unwrap());
    std::fs::remove_dir_all(&d).ok();
    assert_eq!(found.map(|(s, _)| s), Some(ClusterSource::SolvatorXyz));
    assert_eq!(read.unwrap().source, ClusterSource::SolvatorXyz);
}

#[test]
fn a_dir_with_neither_file_has_no_cluster() {
    let d = temp_dir("neither");
    // The OTHER SOLVATOR xyz is not the cluster file.
    std::fs::write(d.join("input.solvator.solventbuild.xyz"), "1\n\nO 0 0 0\n").unwrap();
    let found = find_cluster_file(&d);
    std::fs::remove_dir_all(&d).ok();
    assert!(found.is_none());
}

/// The solute prefix must be the input's elements in order. Synthetic: the labels of rows 0 and 1
/// (C, O) are swapped, coordinates untouched — so the geometry guard alone would pass; only the
/// element check catches it. (Negative control: remove check 2 and this goes red with `Ok`.)
#[test]
fn a_solute_element_order_mismatch_is_named() {
    let mut atoms = property_atoms();
    let e0 = atoms[0].element.clone();
    atoms[0].element = atoms[1].element.clone();
    atoms[1].element = e0;
    match verify_cluster(ClusterSource::PropertyTxt, atoms, &reference()) {
        Err(ParseError::SolutePrefixMismatch { index: 0, expected: 6, got: 8 }) => {}
        other => panic!("expected SolutePrefixMismatch at row 0 (C expected, O got), got {other:?}"),
    }
}

#[test]
fn a_cluster_smaller_than_the_solute_is_refused() {
    let atoms: Vec<ClusterAtom> = property_atoms().into_iter().take(20).collect();
    match verify_cluster(ClusterSource::PropertyTxt, atoms, &reference()) {
        Err(ParseError::LengthMismatch { expected: 27, got: 20, .. }) => {}
        other => panic!("expected LengthMismatch 27 vs 20, got {other:?}"),
    }
}

#[test]
fn an_unknown_element_row_is_refused() {
    let mut atoms = property_atoms();
    atoms[40].element = "Xx".into();
    assert!(matches!(
        verify_cluster(ClusterSource::PropertyTxt, atoms, &reference()),
        Err(ParseError::Malformed { .. })
    ));
}

/// SOLVATOR moves the solute under `FIXSOLUTE FALSE` (measured: job 979d5669, median distance
/// ratio 0.998, up to 1.13 Å per atom), so a moved solute is reported, not rejected. Non-uniform,
/// like that job: three solute atoms displaced by ~1 Å (the K⁺ by 1.13 Å), the rest in place —
/// the classifier says `Mismatch` (pair Δ > 0.5 Å) with a median ratio ≈ 1, which passes.
#[test]
fn a_moved_solute_is_reported_not_rejected() {
    let shifts: [(usize, [f64; 3]); 3] = [(26, [1.13, 0.0, 0.0]), (7, [0.0, 1.0, 0.0]), (25, [0.0, 0.0, 1.0])];
    let mut atoms = property_atoms();
    for (row, d) in shifts {
        let v = atoms[row].xyz.map(Angstrom::angstrom);
        atoms[row].xyz = [v[0] + d[0], v[1] + d[1], v[2] + d[2]].map(Angstrom::from_angstrom);
    }
    let c = verify_cluster(ClusterSource::PropertyTxt, atoms, &reference()).unwrap();
    assert!((c.solute_max_delta_angstrom - 1.13).abs() < 1e-6, "Δ {}", c.solute_max_delta_angstrom);
}

/// A uniform scale that is neither ≈ 1 nor the Bohr↔Å signature — a double conversion (×3.57) or
/// a ×10 — is a named error from the solute check (check 3), not a "moved solute". (Negative
/// control: let `Mismatch` pass unconditionally and the variant becomes `SolventBondLengths`.)
#[test]
fn a_uniformly_scaled_cluster_is_a_scale_error() {
    for scale in [3.57, 10.0] {
        let atoms: Vec<ClusterAtom> = property_atoms()
            .into_iter()
            .map(|a| ClusterAtom {
                element: a.element,
                xyz: a.xyz.map(|v| Angstrom::from_angstrom(v.angstrom() * scale)),
            })
            .collect();
        match verify_cluster(ClusterSource::PropertyTxt, atoms, &reference()) {
            Err(ParseError::SoluteScaleMismatch { median_ratio }) => {
                assert!((median_ratio - scale).abs() < 1e-6, "×{scale}: median {median_ratio}")
            }
            other => panic!("×{scale}: expected SoluteScaleMismatch, got {other:?}"),
        }
    }
}

/// The scale guard ALONE: a solvent-free cluster (the 27 solute rows, `solvent_atoms == 0`) scaled
/// ×3.57 — there is no solvent row for check 4, so only check 3's median band can refuse it. (Negative
/// control: disable the band (`if false && …`) and this returns `Ok` with solute Δ ≈ 9.5 Å.)
#[test]
fn a_scaled_solvent_free_cluster_is_refused_by_the_scale_guard_alone() {
    let atoms: Vec<ClusterAtom> = property_atoms()
        .into_iter()
        .take(27)
        .map(|a| ClusterAtom {
            element: a.element,
            xyz: a.xyz.map(|v| Angstrom::from_angstrom(v.angstrom() * 3.57)),
        })
        .collect();
    match verify_cluster(ClusterSource::PropertyTxt, atoms, &reference()) {
        Err(ParseError::SoluteScaleMismatch { median_ratio }) => {
            assert!((median_ratio - 3.57).abs() < 1e-6, "median {median_ratio}")
        }
        other => panic!("expected SoluteScaleMismatch, got {other:?}"),
    }
}

/// A ONE-atom solute (K⁺) + the four DMF from the fixture: the solute check has no pair, so the
/// solvent-row check (4) is the unit guard. Synthetic — built from the real rows.
fn k_plus_dmf(solvent_scale: f64) -> (Vec<ClusterAtom>, ReferenceGeometry) {
    let full = reference();
    let k = ReferenceGeometry {
        z: vec![full.z[26]],
        xyz_angstrom: vec![full.xyz_angstrom[26]],
        ids: crate::parse::derived_identity_ids(1),
    };
    let rows = property_atoms();
    let mut atoms = vec![rows[26].clone()];
    atoms.extend(rows[27..].iter().map(|a| ClusterAtom {
        element: a.element.clone(),
        xyz: a.xyz.map(|v| Angstrom::from_angstrom(v.angstrom() * solvent_scale)),
    }));
    (atoms, k)
}

#[test]
fn a_one_atom_solute_with_correct_solvent_passes() {
    let (atoms, k) = k_plus_dmf(1.0);
    let c = verify_cluster(ClusterSource::PropertyTxt, atoms, &k).unwrap();
    assert_eq!((c.solute_atoms, c.solvent_atoms), (1, 48));
}

/// The solvent left in Bohr around a one-atom solute → `SolventBondLengths` (nearest-neighbour
/// ratio ≈ 1.6–2.0). (Negative control: drop check 4 and this returns `Ok`.)
#[test]
fn a_one_atom_solute_with_the_solvent_in_bohr_is_refused() {
    let (atoms, k) = k_plus_dmf(1.0 / Angstrom::BOHR_TO_ANGSTROM);
    match verify_cluster(ClusterSource::PropertyTxt, atoms, &k) {
        Err(ParseError::SolventBondLengths { ratio, .. }) => assert!(ratio > 1.3, "{ratio}"),
        other => panic!("expected SolventBondLengths, got {other:?}"),
    }
    // and a spurious ×0.529 the other way
    let (atoms, k) = k_plus_dmf(Angstrom::BOHR_TO_ANGSTROM);
    assert!(matches!(
        verify_cluster(ClusterSource::PropertyTxt, atoms, &k),
        Err(ParseError::SolventBondLengths { .. })
    ));
}

#[test]
fn a_multi_frame_solvator_xyz_is_refused() {
    let d = temp_dir("multiframe");
    let one = std::fs::read_to_string(synthetic_xyz_dir().join(SOLVATOR_XYZ)).unwrap();
    std::fs::write(d.join(SOLVATOR_XYZ), format!("{one}{one}")).unwrap();
    let r = read_cluster(ClusterSource::SolvatorXyz, &d.join(SOLVATOR_XYZ), &reference());
    std::fs::remove_dir_all(&d).ok();
    assert!(matches!(r, Err(ParseError::Malformed { .. })), "{r:?}");
}

// The covalent-radius table check 4 uses (`elements::covalent_radius_angstrom`). It lives in this
// test file (not an inline module of `elements.rs`) so the source pin over non-test files never
// sees its `include_str!`.
/// Every Rust radius equals the frontend table's value for the same symbol — read from
/// `src/scene/covalent-radii.ts` itself, so the two cannot drift apart silently.
#[test]
fn rust_radii_equal_the_frontend_table() {
    let ts = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../src/scene/covalent-radii.ts"));
    let start = ts.find("const COVALENT_RADIUS_ANGSTROM").expect("the single-bond table");
    let body = &ts[start..start + ts[start..].find("};").expect("table end")];
    let re = regex::Regex::new(r"\b([A-Z][a-z]?):\s*([0-9.]+)").unwrap();
    let ts_table: std::collections::HashMap<&str, f64> = re
        .captures_iter(body)
        .map(|c| (c.get(1).unwrap().as_str(), c[2].parse().unwrap()))
        .collect();
    assert!(ts_table.len() > 50, "parsed the TS table: {} entries", ts_table.len());
    let symbols = [
        "H", "Li", "Be", "B", "C", "N", "O", "F", "Na", "Mg", "Al", "Si", "P", "S", "Cl", "K",
        "Ca", "Ga", "Ge", "As", "Se", "Br", "Rb", "Sr", "In", "Sn", "Sb", "Te", "I", "Cs", "Ba",
        "Tl", "Pb", "Bi",
    ];
    for s in symbols {
        assert_eq!(crate::parse::elements::covalent_radius_angstrom(s), ts_table.get(s).copied(), "{s}");
    }
    // Absent on purpose: a noble gas and a transition metal are skipped, not guessed.
    assert_eq!(crate::parse::elements::covalent_radius_angstrom("Ar"), None);
    assert_eq!(crate::parse::elements::covalent_radius_angstrom("Fe"), None);
}
