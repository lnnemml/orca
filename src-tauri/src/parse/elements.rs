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

/// Cordero 2008 single-bond covalent radius (Å) for **bond perception** (ADR-027 W1-M amendment,
/// item 2: `compare_geometry`'s bonds formed and broken): every entry of the frontend's
/// single-bond table `COVALENT_RADIUS_ANGSTROM` in `src/scene/covalent-radii.ts`, noble gases and
/// transition metals included, pinned by a parity test over **all** its symbols
/// (`mcp/tools/compare_tests.rs::perception_radii_equal_every_frontend_entry`). A separate table
/// from [`covalent_radius_angstrom`] on purpose: that one keeps its main-group scope, so the SOLVATOR
/// solvent-row check and its measured band stay as they are. Identity with the sidecar's ASE radii
/// is not claimed. An absent element is `None`: the pair is skipped and counted, never guessed.
pub fn perception_radius_angstrom(symbol: &str) -> Option<f64> {
    Some(match symbol {
        "H" => 0.31, "He" => 0.28,
        "Li" => 1.28, "Be" => 0.96, "B" => 0.84, "C" => 0.76, "N" => 0.71, "O" => 0.66, "F" => 0.57, "Ne" => 0.58,
        "Na" => 1.66, "Mg" => 1.41, "Al" => 1.21, "Si" => 1.11, "P" => 1.07, "S" => 1.05, "Cl" => 1.02, "Ar" => 1.06,
        "K" => 2.03, "Ca" => 1.76, "Sc" => 1.7, "Ti" => 1.6, "V" => 1.53, "Cr" => 1.39, "Mn" => 1.39, "Fe" => 1.32,
        "Co" => 1.26, "Ni" => 1.24, "Cu" => 1.32, "Zn" => 1.22, "Ga" => 1.22, "Ge" => 1.2, "As" => 1.19, "Se" => 1.2,
        "Br" => 1.2, "Kr" => 1.16,
        "Rb" => 2.2, "Sr" => 1.95, "Y" => 1.9, "Zr" => 1.75, "Nb" => 1.64, "Mo" => 1.54, "Ru" => 1.46, "Rh" => 1.42,
        "Pd" => 1.39, "Ag" => 1.45, "Cd" => 1.44, "In" => 1.42, "Sn" => 1.39, "Sb" => 1.39, "Te" => 1.38, "I" => 1.39,
        "Xe" => 1.4,
        "Cs" => 2.44, "Ba" => 2.15, "La" => 2.07, "Hf" => 1.75, "Ta" => 1.7, "W" => 1.62, "Re" => 1.51, "Os" => 1.44,
        "Ir" => 1.41, "Pt" => 1.36, "Au" => 1.36, "Hg" => 1.32, "Tl" => 1.45, "Pb" => 1.46, "Bi" => 1.48,
        _ => return None,
    })
}

/// The s-block metals whose contacts are ionic, not covalent bonds: a Rust copy of
/// `CATION_ELEMENTS` in `src/viewer/bond-display.ts` (groups 1 and 2), pinned by a parity test
/// (`mcp/tools/compare_tests.rs::cation_elements_equal_the_frontend_set`). `compare_geometry` puts a
/// pair with such an end in its own contact lists (ADR-027 W1-M amendment, item 2, F2).
pub const CATION_ELEMENTS: [&str; 10] = ["Li", "Na", "K", "Rb", "Cs", "Be", "Mg", "Ca", "Sr", "Ba"];

/// Whether `symbol` (ORCA's casing) is one of [`CATION_ELEMENTS`].
pub fn is_cation_element(symbol: &str) -> bool {
    CATION_ELEMENTS.contains(&symbol)
}
