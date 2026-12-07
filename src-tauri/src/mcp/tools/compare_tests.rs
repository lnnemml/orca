//! The `compare_geometry` core (ADR-027 W1-M amendment, item 2): the Rust/TS parity of the
//! perception radii and the s-block set, the atoms-compared rules, the perception lists and their cap.

use serde_json::json;

use super::compare::{compare_atoms, Comparison, CHANGE_LIST_MAX};
use super::superpose_tests::{goat_member, moved, test_rotation};
use super::test_support::{assert_fits, unitless_numeric_keys};
use super::ToolError;
use crate::mcp::classify::SourceAtom;
use crate::parse::elements::{covalent_radius_angstrom, perception_radius_angstrom, symbol_of, CATION_ELEMENTS};

fn atom(element: &str, x: f64, y: f64, z: f64) -> SourceAtom {
    SourceAtom { element: element.into(), x_ang: x, y_ang: y, z_ang: z }
}

fn refusal(r: Result<Comparison, ToolError>) -> String {
    match r {
        Err(ToolError::Refused(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Every symbol of the frontend's single-bond table, with its value, and no Rust entry it lacks:
/// checked over all 118 elements both ways. NEGATIVE CONTROL (`ctl:perception_parity`): delete the
/// `"Xe"` row from `perception_radius_angstrom` → red on Xe.
#[test]
fn perception_radii_equal_every_frontend_entry() {
    let ts = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../src/scene/covalent-radii.ts"));
    let start = ts.find("const COVALENT_RADIUS_ANGSTROM").expect("the single-bond table");
    let body = &ts[start..start + ts[start..].find("};").expect("table end")];
    let re = regex::Regex::new(r"\b([A-Z][a-z]?):\s*([0-9.]+)").unwrap();
    let table: std::collections::HashMap<String, f64> =
        re.captures_iter(body).map(|c| (c[1].to_string(), c[2].parse().unwrap())).collect();
    assert!(table.len() >= 60, "parsed the TS table: {} entries", table.len());
    for z in 1..=118u8 {
        let s = symbol_of(z).unwrap();
        assert_eq!(perception_radius_angstrom(s), table.get(s).copied(), "[ctl:perception_parity] {s}");
    }
    // The SOLVATOR table keeps its main-group scope (its own parity test is unchanged).
    assert_eq!((covalent_radius_angstrom("Fe"), perception_radius_angstrom("Fe")), (None, Some(1.32)));
}

/// The Rust copy of `CATION_ELEMENTS` equals the frontend set. NEGATIVE CONTROL
/// (`ctl:cation_parity`): drop `"Ba"` from the Rust array → red.
#[test]
fn cation_elements_equal_the_frontend_set() {
    let ts = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../src/viewer/bond-display.ts"));
    let start = ts.find("export const CATION_ELEMENTS").expect("the cation set");
    let body = &ts[start..start + ts[start..].find("]);").expect("set end")];
    let re = regex::Regex::new(r#""([A-Z][a-z]?)""#).unwrap();
    let mut from_ts: Vec<String> = re.captures_iter(body).map(|c| c[1].to_string()).collect();
    let mut from_rust: Vec<String> = CATION_ELEMENTS.iter().map(|s| s.to_string()).collect();
    from_ts.sort();
    from_rust.sort();
    assert_eq!(from_rust, from_ts, "[ctl:cation_parity]");
}

/// Methanol with its O–H at `oh` Å, and a K⁺ `k_o` Å from the O, on the side away from the C and the
/// hydrogens (so the K···O pair is its only contact under 1.2 (r_K + r_X)).
fn methanol_and_k(oh: f64, k_o: f64) -> Vec<SourceAtom> {
    vec![
        atom("C", 0.0, 0.0, 0.0),
        atom("O", 1.43, 0.0, 0.0),
        atom("H", 1.43 + oh * 0.3, oh * 0.954, 0.0),
        atom("H", -0.36, 1.03, 0.0),
        atom("H", -0.36, -0.51, 0.89),
        atom("H", -0.36, -0.51, -0.89),
        atom("K", 1.43 + k_o * std::f64::consts::FRAC_1_SQRT_2, -k_o * std::f64::consts::FRAC_1_SQRT_2, 0.0),
    ]
}

/// A broken O–H lands in `bonds_broken`, and the K⁺···O contact lands in `cation_contacts_formed`,
/// not in `bonds_formed`. NEGATIVE CONTROL (`ctl:cation_lists`): route every pair as covalent (drop
/// `is_cation_element` from the match) → the K···O pair is in `bonds_formed`, red.
#[test]
fn a_k_o_contact_goes_to_the_cation_list_not_the_bond_list() {
    let a = methanol_and_k(0.96, 5.0);
    let b = methanol_and_k(2.1, 2.8);
    let c = compare_atoms(&a, &b, None).unwrap();
    assert_eq!(c.bonds_formed_count, 0, "[ctl:cation_lists] {:?}", c.bonds_formed);
    assert_eq!(c.cation_contacts_formed_count, 1);
    let k = &c.cation_contacts_formed[0];
    assert_eq!((k.atom_a_index, k.atom_b_index, k.distance_a_ang, k.distance_b_ang, k.threshold_ang), (1, 6, 5.0, 2.8, 3.228));
    assert_eq!(c.bonds_broken_count, 1);
    let oh = &c.bonds_broken[0];
    assert_eq!((oh.atom_a_index, oh.atom_b_index, oh.threshold_ang), (1, 2, 1.164));
    assert!(oh.distance_a_ang < 1.164 && oh.distance_b_ang > 1.164);
    assert_eq!(c.unperceived_pair_count, 0);
    assert_eq!(c.atom_count, 7);
    let v = serde_json::to_value(&c).unwrap();
    assert_eq!(unitless_numeric_keys(&v, &[]), Vec::<String>::new());
}

#[test]
fn the_largest_distance_change_is_named_with_its_pair() {
    let a = methanol_and_k(0.96, 5.0);
    let b = methanol_and_k(0.96, 2.8);
    let c = compare_atoms(&a, &b, None).unwrap();
    assert_eq!(c.pair_indices, Some([1, 6]), "K moved 2.2 Å straight at O");
    assert!((c.max_abs_distance_delta_ang.unwrap() - 2.2).abs() < 1e-12);
}

/// A rotated and translated copy: RMSD 0, no change, the largest |Δd| at round-off.
#[test]
fn a_rotated_copy_compares_equal() {
    let pts = goat_member(0);
    let a: Vec<SourceAtom> = pts.iter().map(|p| atom("C", p[0], p[1], p[2])).collect();
    let b: Vec<SourceAtom> =
        moved(&pts, &test_rotation(), [1.0, 2.0, 3.0]).iter().map(|p| atom("C", p[0], p[1], p[2])).collect();
    let c = compare_atoms(&a, &b, None).unwrap();
    assert!(c.rmsd_ang < 1e-9 && c.max_abs_distance_delta_ang.unwrap() < 1e-9, "{c:?}");
    assert_eq!(c.bonds_formed_count + c.bonds_broken_count, 0);
}

#[test]
fn the_element_sequence_rules_refuse_by_name() {
    let a = methanol_and_k(0.96, 5.0);
    let mut b = a.clone();
    b.pop();
    assert!(refusal(compare_atoms(&a, &b, None)).contains("a has 7 atoms and b has 6"));
    let mut b = a.clone();
    b[3].element = "F".into();
    let why = refusal(compare_atoms(&a, &b, None));
    assert!(why.contains("differ first at atom 3: H in a, F in b") && why.contains("`atoms`"), "{why}");
    // With `atoms`, the agreeing atoms compare; a disagreeing, out-of-range or repeated index is refused.
    assert_eq!(compare_atoms(&a, &b, Some(&[0, 1, 2])).unwrap().atom_count, 3);
    assert!(refusal(compare_atoms(&a, &b, Some(&[0, 3]))).contains("atom 3 is H in a and F in b"));
    assert!(refusal(compare_atoms(&a, &b, Some(&[0, 7]))).contains("atom index 7 is out of range"));
    assert!(refusal(compare_atoms(&a, &b, Some(&[0, 1, 0]))).contains("given twice"));
    assert!(refusal(compare_atoms(&a, &b, Some(&[]))).contains("empty"));
    // A solute prefix against a longer cluster: the common indices compare.
    let mut cluster = a.clone();
    cluster.push(atom("O", 9.0, 9.0, 9.0));
    assert_eq!(compare_atoms(&a, &cluster, Some(&[0, 1, 2, 3, 4, 5, 6])).unwrap().atom_count, 7);
}

/// Non-finite and coincident coordinates go through `measure`'s refusals, naming the source.
#[test]
fn non_finite_or_coincident_coordinates_are_refused() {
    let a = methanol_and_k(0.96, 5.0);
    let mut b = a.clone();
    b[2].y_ang = f64::INFINITY;
    assert!(refusal(compare_atoms(&a, &b, None)).contains("source b: atom 2 has a coordinate that is not a finite number"));
    let mut b = a.clone();
    b[4] = b[3].clone();
    assert!(refusal(compare_atoms(&a, &b, None)).contains("source b: atoms 3 and 4 coincide"));
}

/// An element absent from the perception table is skipped and counted, never given a radius.
#[test]
fn a_pair_without_a_radius_is_counted_not_guessed() {
    let mut a = methanol_and_k(0.96, 5.0);
    a[6].element = "U".into();
    let mut b = methanol_and_k(0.96, 2.0);
    b[6].element = "U".into();
    let c = compare_atoms(&a, &b, None).unwrap();
    assert_eq!(c.unperceived_pair_count, 6, "U pairs with each of the other six");
    assert_eq!(c.bonds_formed_count + c.cation_contacts_formed_count, 0);
}

/// Four well-separated blocks of 75 pairs each (600 atoms): C–C bonds formed and broken, K–O
/// contacts formed and broken. Every list is cut to 50 with its full count, ordered by |Δd|
/// descending, and the result fits the cap.
pub(crate) fn six_hundred_atoms() -> (Vec<SourceAtom>, Vec<SourceAtom>) {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let blocks = [("C", "C", 2.5, 1.5), ("C", "C", 1.5, 2.5), ("K", "O", 4.0, 2.8), ("K", "O", 2.8, 4.0)];
    for (block, &(e1, e2, da, db)) in blocks.iter().enumerate() {
        for k in 0..75 {
            let (x, y) = (k as f64 * 10.0, block as f64 * 100.0);
            let shrink = k as f64 * 0.001; // |Δd| differs per pair, so the order is testable
            a.push(atom(e1, x, y, 0.0));
            a.push(atom(e2, x, y, da));
            b.push(atom(e1, x, y, 0.0));
            b.push(atom(e2, x, y, if db > da { db - shrink } else { db + shrink }));
        }
    }
    (a, b)
}

#[test]
fn every_list_is_capped_with_its_count_and_fits_at_600_atoms() {
    let (a, b) = six_hundred_atoms();
    assert_eq!(a.len(), 600);
    let c = compare_atoms(&a, &b, None).unwrap();
    for (name, list, count) in [
        ("bonds_formed", &c.bonds_formed, c.bonds_formed_count),
        ("bonds_broken", &c.bonds_broken, c.bonds_broken_count),
        ("cation_contacts_formed", &c.cation_contacts_formed, c.cation_contacts_formed_count),
        ("cation_contacts_broken", &c.cation_contacts_broken, c.cation_contacts_broken_count),
    ] {
        assert_eq!((list.len(), count), (CHANGE_LIST_MAX, 75), "{name}");
        let deltas: Vec<f64> = list.iter().map(|e| (e.distance_b_ang - e.distance_a_ang).abs()).collect();
        assert!(deltas.windows(2).all(|w| w[0] >= w[1]), "{name} ordered by |Δd| descending: {deltas:?}");
        assert_eq!(list[0].atom_a_index % 150, 0, "{name}: the first pair of its block changes most");
    }
    assert_fits(&json!({ "a": "job:".to_string() + &"x".repeat(196), "b": "job:".to_string() + &"y".repeat(196), "comparison": c }), "compare_geometry at 600 atoms");
    let mut over = a.clone();
    over.push(atom("C", -50.0, 0.0, 0.0));
    let mut over_b = b.clone();
    over_b.push(atom("C", -50.0, 0.0, 0.0));
    assert!(refusal(compare_atoms(&over, &over_b, None)).contains("above compare_geometry's cap of 600"));
    let all: Vec<usize> = (0..601).collect();
    assert!(refusal(compare_atoms(&over, &over_b, Some(&all))).contains("`atoms` has 601 indices"));
}

/// A source larger than 600 atoms (a big SOLVATOR cluster) is compared through `atoms`: the cap
/// counts compared atoms, and the core does not depend on `get_geometry`'s whole-source cap
/// (amendment rev. 1).
#[test]
fn a_source_over_600_atoms_compares_through_atoms() {
    let (mut a, mut b) = six_hundred_atoms();
    for k in 0..100 {
        a.push(atom("O", -20.0 - 3.0 * k as f64, -50.0, 0.0));
        b.push(atom("O", -20.0 - 3.0 * k as f64, -50.0, 0.0));
    }
    assert_eq!(a.len(), 700);
    let first: Vec<usize> = (0..600).collect();
    assert_eq!(compare_atoms(&a, &b, Some(&first)).unwrap().atom_count, 600);
    assert!(refusal(compare_atoms(&a, &b, None)).contains("700 atoms compared"));
}
