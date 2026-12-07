//! `list_molecules` (ADR-027 W1-M amendment, item 4): the stored molecules, reagents included, so the
//! agent can name one as `molecule:<id>` (names are not unique, so `molecule:<name>` is not a reference
//! form). Newest first, paged.
//!
//! - **Derived, not stored (rule #9):** `atom_count` and `formula` come from the stored xyz, read by the
//!   app's xyz reader — not the `formula` column, which reagents leave empty. An xyz that does not read
//!   gives `null` for both and `xyz_readable: false`, never a guess. The formula is in Hill order (C,
//!   then H, then the rest alphabetically; alphabetical throughout without carbon), cut to
//!   [`FORMULA_MAX_BYTES`].
//! - **Multiplicity's source:** a reagent is created with the stored default 1
//!   (`commands::molecules::create_reagent_conn`), so its `multiplicity_source` says so; any other
//!   molecule's is the stored value.
//! - **`name_contains`** is a substring match by SQLite `LIKE` (ASCII case-insensitive) with `%`, `_`
//!   and `\` escaped, so they match themselves.
//! - **Bounds:** default page [`MOLECULES_DEFAULT`], at most [`MOLECULES_MAX`] (100 worst-case rows
//!   exceed the cap); names cut to [`MOLECULE_NAME_MAX_BYTES`].

use rusqlite::{params, Connection};
use serde::Serialize;

use super::{clip, page_limit, within_cap, ToolError, RESULT_CAP_BYTES};
use crate::parse::xyz::XyzFile;

pub const MOLECULES_DEFAULT: u32 = 50;
pub const MOLECULES_MAX: u32 = 80;
pub const MOLECULE_NAME_MAX_BYTES: usize = 120;
pub const FORMULA_MAX_BYTES: usize = 32;
/// `name_contains` longer than this is refused.
pub const NAME_FILTER_MAX_CHARS: usize = 200;

/// One molecule.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MoleculeView {
    pub id: String,
    pub name: String,
    pub name_truncated: bool,
    /// Dimensionless (the stored column).
    pub charge: i64,
    /// Dimensionless (the stored column).
    pub multiplicity: i64,
    pub multiplicity_source: &'static str,
    /// From the stored xyz; `None` when it does not read.
    pub atom_count: Option<usize>,
    /// Hill order, from the stored xyz; `None` when it does not read.
    pub formula: Option<String>,
    pub formula_truncated: bool,
    pub xyz_readable: bool,
    pub created_at_utc: String,
    pub is_reagent: bool,
}

/// One page of molecules, newest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MoleculesPage {
    pub molecules: Vec<MoleculeView>,
    /// Every molecule the filter matches.
    pub total_count: usize,
    pub offset: usize,
    pub limit: u32,
    pub next_offset: Option<usize>,
}

/// `text` as a `LIKE` pattern matching it as a substring: `\`, `%` and `_` escaped (`ESCAPE '\'`).
pub fn like_substring(text: &str) -> String {
    let mut out = String::from("%");
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// The Hill formula of `elements` (C first, then H, then alphabetical; alphabetical without C).
pub fn hill_formula(elements: &[String]) -> String {
    let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for e in elements {
        *counts.entry(e.as_str()).or_default() += 1;
    }
    let mut out = String::new();
    let mut put = |e: &str, n: usize| {
        out.push_str(e);
        if n > 1 {
            out.push_str(&n.to_string());
        }
    };
    if let Some(c) = counts.remove("C") {
        put("C", c);
        if let Some(h) = counts.remove("H") {
            put("H", h);
        }
    }
    for (e, n) in counts {
        put(e, n);
    }
    out
}

/// `list_molecules`: one page, newest first (`created_at DESC, id DESC`), reagents included.
pub fn list_molecules(conn: &Connection, name_contains: Option<&str>, offset: Option<usize>, limit: Option<u32>) -> Result<MoleculesPage, ToolError> {
    if let Some(f) = name_contains {
        if f.chars().count() > NAME_FILTER_MAX_CHARS {
            return Err(ToolError::refused(format!("name_contains is longer than {NAME_FILTER_MAX_CHARS} characters")));
        }
    }
    let pattern = name_contains.map(like_substring);
    let offset = offset.unwrap_or(0);
    let limit = page_limit(limit, MOLECULES_DEFAULT, MOLECULES_MAX);
    let total_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM molecules WHERE ?1 IS NULL OR name LIKE ?1 ESCAPE '\\'",
            params![pattern],
            |r| r.get(0),
        )
        .map_err(|e| ToolError::App(e.into()))?;
    let mut stmt = conn
        .prepare(
            "SELECT id, name, xyz, charge, multiplicity, created_at, is_reagent FROM molecules \
             WHERE ?1 IS NULL OR name LIKE ?1 ESCAPE '\\' ORDER BY created_at DESC, id DESC LIMIT ?2 OFFSET ?3",
        )
        .map_err(|e| ToolError::App(e.into()))?;
    let rows = stmt
        .query_map(params![pattern, limit as i64, offset as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, bool>(6)?,
            ))
        })
        .map_err(|e| ToolError::App(e.into()))?;
    let mut molecules = Vec::new();
    for row in rows {
        let (id, name, xyz, charge, multiplicity, created_at, is_reagent) = row.map_err(|e| ToolError::App(e.into()))?;
        let elements = XyzFile::parse(&xyz).ok().and_then(|f| f.first_frame()).map(|(e, _)| e).filter(|e| !e.is_empty());
        let (formula, formula_truncated) = match &elements {
            Some(e) => {
                let (f, cut) = clip(&hill_formula(e), FORMULA_MAX_BYTES);
                (Some(f), cut)
            }
            None => (None, false),
        };
        let (name, name_truncated) = clip(&name, MOLECULE_NAME_MAX_BYTES);
        molecules.push(MoleculeView {
            id,
            name,
            name_truncated,
            charge,
            multiplicity,
            multiplicity_source: if is_reagent { "stored default 1 (a reagent is created with multiplicity 1)" } else { "stored" },
            atom_count: elements.as_ref().map(Vec::len),
            formula,
            formula_truncated,
            xyz_readable: elements.is_some(),
            created_at_utc: created_at,
            is_reagent,
        });
    }
    let total_count = total_count as usize;
    let end = offset.saturating_add(molecules.len());
    let page = MoleculesPage { total_count, offset, limit, next_offset: (!molecules.is_empty() && end < total_count).then_some(end), molecules };
    within_cap(page, RESULT_CAP_BYTES)
}
