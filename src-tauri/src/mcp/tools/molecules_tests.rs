//! Tests for `list_molecules` (ADR-027 W1-M amendment, item 4).

use rusqlite::params;

use super::molecules::{hill_formula, like_substring, list_molecules, FORMULA_MAX_BYTES, MOLECULES_MAX, MOLECULE_NAME_MAX_BYTES};
use super::test_support::{assert_fits, id36, unitless_numeric_keys};
use crate::mcp::test_db::TestDb;

const WATER: &str = "3\nwater\nO 0.0 0.0 0.117790\nH 0.0 0.755453 -0.471161\nH 0.0 -0.755453 -0.471161\n";

fn insert(db: &TestDb, id: &str, name: &str, xyz: &str, reagent: bool, created: &str) {
    db.conn
        .execute(
            "INSERT INTO molecules (id, name, formula, xyz, charge, multiplicity, is_reagent, created_at) VALUES (?1, ?2, '', ?3, ?4, 1, ?5, ?6)",
            params![id, name, xyz, if reagent { -1 } else { 0 }, reagent, created],
        )
        .unwrap();
}

/// Reagents are listed with the user's molecules, newest first; atom count and Hill formula come from
/// the stored xyz (the `formula` column is empty here), and an unreadable xyz gives nulls, not a guess.
/// NEGATIVE CONTROL (`ctl:molecules_reagents`): `AND is_reagent = 0` in both queries → red.
#[test]
fn reagents_are_listed_with_derived_formula_and_atom_count() {
    let db = TestDb::new("tools-molecules");
    insert(&db, "w", "water", WATER, false, "2026-12-01 10:00:00");
    insert(&db, "k", "KOtBu", "1\nK\nK 0 0 0\n", true, "2026-12-02 10:00:00");
    insert(&db, "bad", "broken", "not xyz", false, "2026-12-03 10:00:00");
    let p = list_molecules(&db.conn, None, None, None).unwrap();
    assert_eq!(p.molecules.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["bad", "k", "w"], "[ctl:molecules_reagents]");
    assert_eq!(p.total_count, 3);
    let (bad, k, w) = (&p.molecules[0], &p.molecules[1], &p.molecules[2]);
    assert_eq!((w.atom_count, w.formula.as_deref(), w.xyz_readable, w.is_reagent), (Some(3), Some("H2O"), true, false));
    assert_eq!((k.is_reagent, k.charge, k.multiplicity), (true, -1, 1));
    assert!(k.multiplicity_source.starts_with("stored default 1"), "{}", k.multiplicity_source);
    assert_eq!(w.multiplicity_source, "stored");
    assert_eq!((bad.atom_count, bad.formula.as_deref(), bad.xyz_readable), (None, None, false));
    assert_eq!(w.created_at_utc, "2026-12-01 10:00:00");
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(unitless_numeric_keys(&v, &["charge", "multiplicity", "offset", "limit", "next_offset"]), Vec::<String>::new());
}

/// `%` and `_` in `name_contains` match themselves. NEGATIVE CONTROL (`ctl:molecules_like_escape`):
/// pass the filter to `LIKE` unescaped → `50%` also matches `500 mg`, red.
#[test]
fn name_contains_escapes_like_wildcards() {
    let db = TestDb::new("tools-molecules-like");
    insert(&db, "a", "KOH 50% aq", WATER, false, "2026-12-01 10:00:00");
    insert(&db, "b", "KOH 500 mg", WATER, false, "2026-12-01 10:00:01");
    insert(&db, "c", "tert_butyl", WATER, false, "2026-12-01 10:00:02");
    insert(&db, "d", "tertXbutyl", WATER, false, "2026-12-01 10:00:03");
    let ids = |f: &str| list_molecules(&db.conn, Some(f), None, None).unwrap().molecules.into_iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(ids("50%"), ["a"], "[ctl:molecules_like_escape]");
    assert_eq!(ids("t_b"), ["c"], "[ctl:molecules_like_escape]");
    assert_eq!(ids("koh"), ["b", "a"], "ASCII case-insensitive");
    assert_eq!(like_substring(r"a\%_"), r"%a\\\%\_%");
    assert!(list_molecules(&db.conn, Some(&"x".repeat(201)), None, None).is_err());
}

#[test]
fn the_formula_is_in_hill_order() {
    let e = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(hill_formula(&e(&["O", "C", "H", "H", "H", "H", "S", "Br"])), "CH4BrOS");
    assert_eq!(hill_formula(&e(&["K", "O", "H"])), "HKO", "no carbon: alphabetical, H included");
    assert_eq!(hill_formula(&e(&["C", "C"])), "C2");
}

/// The largest page: 100 molecules with escape-heavy names and a 200-atom, ten-element xyz, asked for
/// 1,000 — cut to 80, the names to 120 bytes and the formula to 32, and the page fits. NEGATIVE CONTROL
/// (`ctl:molecules_cap`): lift the page cap to 100 → over the cap, red.
#[test]
fn the_largest_list_molecules_page_fits() {
    let db = TestDb::new("tools-molecules-big");
    let elements = ["C", "H", "N", "O", "F", "P", "S", "Cl", "Br", "Si", "B", "Se", "Na", "K", "Li", "Mg"];
    let mut xyz = String::from("200\nbig\n");
    for i in 0..200 {
        xyz.push_str(&format!("{} {} 0 0\n", elements[i % elements.len()], i as f64 * 1.5));
    }
    for i in 0..100 {
        insert(&db, &id36(&format!("m{i}")), &"\"\\\u{1}".repeat(400), &xyz, i % 2 == 0, "2026-12-01 10:00:00");
    }
    let p = list_molecules(&db.conn, None, None, Some(1_000)).expect("[ctl:molecules_cap] the largest page is served");
    assert_eq!((p.molecules.len(), p.limit, p.next_offset), (MOLECULES_MAX as usize, MOLECULES_MAX, Some(80)), "[ctl:molecules_cap]");
    let m = &p.molecules[0];
    assert!(m.name_truncated && m.formula_truncated && m.formula.as_ref().unwrap().len() <= FORMULA_MAX_BYTES);
    assert!(serde_json::to_string(&m.name).unwrap().len() <= MOLECULE_NAME_MAX_BYTES + 2);
    assert_fits(&p, "[ctl:molecules_cap]");
}
