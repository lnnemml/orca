//! Element symbol ↔ atomic number, shared by every artifact reader.
//!
//! Used to cross-check a `$Geometry` block's element column against a population
//! block's `&ATNO` array (atomic numbers): the two must agree in order, or the
//! charges would be shown on the wrong atoms (the seam ADR-010/ADR-012 guard).

/// Symbols indexed by atomic number. `SYMBOLS[0]` is a placeholder so `SYMBOLS[z]`
/// reads naturally for `z` in 1..=118.
const SYMBOLS: [&str; 119] = [
    "n", // 0 — placeholder (neutron / none), never a real atom
    "H", "He", "Li", "Be", "B", "C", "N", "O", "F", "Ne", "Na", "Mg", "Al", "Si",
    "P", "S", "Cl", "Ar", "K", "Ca", "Sc", "Ti", "V", "Cr", "Mn", "Fe", "Co", "Ni",
    "Cu", "Zn", "Ga", "Ge", "As", "Se", "Br", "Kr", "Rb", "Sr", "Y", "Zr", "Nb",
    "Mo", "Tc", "Ru", "Rh", "Pd", "Ag", "Cd", "In", "Sn", "Sb", "Te", "I", "Xe",
    "Cs", "Ba", "La", "Ce", "Pr", "Nd", "Pm", "Sm", "Eu", "Gd", "Tb", "Dy", "Ho",
    "Er", "Tm", "Yb", "Lu", "Hf", "Ta", "W", "Re", "Os", "Ir", "Pt", "Au", "Hg",
    "Tl", "Pb", "Bi", "Po", "At", "Rn", "Fr", "Ra", "Ac", "Th", "Pa", "U", "Np",
    "Pu", "Am", "Cm", "Bk", "Cf", "Es", "Fm", "Md", "No", "Lr", "Rf", "Db", "Sg",
    "Bh", "Hs", "Mt", "Ds", "Rg", "Cn", "Nh", "Fl", "Mc", "Lv", "Ts", "Og",
];

/// Atomic number for an element symbol (case-sensitive, ORCA's own casing). A
/// fragment suffix like `C(1)` (measured in GOAT/xTB `$Geometry`) must be stripped
/// by the caller before calling this.
pub fn z_of(symbol: &str) -> Option<u8> {
    SYMBOLS
        .iter()
        .position(|&s| s == symbol)
        .filter(|&z| z > 0)
        .map(|z| z as u8)
}

/// Element symbol for an atomic number (1..=118).
pub fn symbol_of(z: u8) -> Option<&'static str> {
    let z = z as usize;
    if (1..SYMBOLS.len()).contains(&z) {
        Some(SYMBOLS[z])
    } else {
        None
    }
}

/// Strip an ORCA fragment suffix, e.g. `C(1)` → `C` (measured in GOAT/xTB
/// `$Geometry`; ordinary jobs have a bare symbol).
pub fn strip_fragment_suffix(symbol: &str) -> &str {
    match symbol.find('(') {
        Some(i) => &symbol[..i],
        None => symbol,
    }
}

/// Cordero 2008 single-bond covalent radius (Å) for the MAIN-GROUP elements — the same values as
/// the frontend's `src/scene/covalent-radii.ts` (one source, pinned by a parity test that reads the
/// TS file, `solvator/tests.rs::rust_radii_equal_the_frontend_table`), used by the SOLVATOR
/// cluster's solvent-row sanity check (`solvator.rs`). Deliberately small: noble gases and
/// transition metals are absent, and an absent element is skipped by that check, never given a
/// guessed radius.
pub fn covalent_radius_angstrom(symbol: &str) -> Option<f64> {
    Some(match symbol {
        "H" => 0.31,
        "Li" => 1.28, "Be" => 0.96, "B" => 0.84, "C" => 0.76, "N" => 0.71, "O" => 0.66, "F" => 0.57,
        "Na" => 1.66, "Mg" => 1.41, "Al" => 1.21, "Si" => 1.11, "P" => 1.07, "S" => 1.05, "Cl" => 1.02,
        "K" => 2.03, "Ca" => 1.76, "Ga" => 1.22, "Ge" => 1.2, "As" => 1.19, "Se" => 1.2, "Br" => 1.2,
        "Rb" => 2.2, "Sr" => 1.95, "In" => 1.42, "Sn" => 1.39, "Sb" => 1.39, "Te" => 1.38, "I" => 1.39,
        "Cs" => 2.44, "Ba" => 2.15, "Tl" => 1.45, "Pb" => 1.46, "Bi" => 1.48,
        _ => return None,
    })
}

