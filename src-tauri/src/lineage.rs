//! Geometry lineage (ADR-031): where a job's coordinates came from, **checked against the
//! coordinates**. This module is the pure core (unit L1): the ref grammar and its canonical form
//! ([`LineageRef`]), the three states a job's source can be in ([`SourceStamp`]), and the one
//! decision every Rust writer except MCP makes ([`stamp_for`]). The columns are schema v27 (L2);
//! every write of them goes through [`SourceStamp::columns`] — the job insert
//! (`commands::jobs::create_job_with_source_conn`) and the backfill writer
//! ([`backfill::write_backfilled_stamp_conn`]). The startup pass [`backfill::backfill_sources_conn`]
//! runs at app start behind the `lineage_backfill` marker ([`backfill::backfill_on_startup`], wired
//! in `lib.rs` between `init_db` and `app.manage`). The writers (L3) are the three
//! derived-create commands — `create_optts_job` (its [`SourceFrame`]), `create_reopt_job`
//! ([`reopt_claim`]) and `create_neb_job` (`job:<reactant>`, D3), each deciding its stamp with
//! [`stamp_for`] — and MCP `create_job`'s step A ([`mcp_source_stamp`]).
//!
//! **The grammar (§2).** A lineage ref is MCP's [`SourceRef`] (`job:`, `/scan:`, `/neb:`, `/goat:`,
//! `/irc:F|B|TS` (ADR-029 §1), `molecule:`, `smiles:`) or the lineage-only
//! `job:<id>/mode:<k>:<±δ>` (F1). MCP's parser is not touched and refuses `mode:`, so `create_job`
//! cannot take one without a change visible in the types. [`LineageRef`]'s `Display` is the **one**
//! canonical formatter; [`LineageRef::parse_canonical`]
//! accepts a text only if formatting what it parsed gives the same text back (`scan:007` and an
//! unsigned δ are refused). A writer asserts the round-trip on the ref it records (rule #9 on our own
//! format); a failure is a bug, an internal error that refuses the create.
//!
//! **The check (§3).** [`stamp_for`] resolves the claimed ref to atoms on the caller's connection
//! (MCP's `resolve_db_conn`, which never takes the lock), recomputes a mode displacement in Rust
//! for `mode:` (a deliberate second implementation of the TypeScript `modeFrameCoords`: a
//! post-condition recomputes, it does not call the code it checks), and compares the atoms with the
//! input's strict `* xyz` block through the assembly's comparison (`assemble::check_same_atoms`): same
//! count, same elements, every component within `COORD_TOLERANCE_ANG` (1e-6 Å). A match is
//! [`SourceStamp::Recorded`]; anything else is [`SourceStamp::Unrecorded`] with the reason, and the
//! create goes on (D4).
//!
//! **Units (rule #11).** Every geometry here is already Å at its reader's boundary: the stored
//! `final_geometry`, the scan point files and GOAT/NEB `.xyz` frames (`wiki/orca/parse-sources.md`),
//! and the input's `* xyz` block (ORCA's default Å). `δ` is Å by definition (§2). The `.hess` mode
//! vector is dimensionless and normalised (Σv² = 1, checked by `mode_column`); `δ / vmax` scales it
//! to Å.

use std::fmt;

use rusqlite::Connection;

use crate::error::AppError;
use crate::mcp::assemble::{check_same_atoms, read_coordinate_block, AtomsMismatch};
use crate::mcp::classify::{normalise_element, SourceAtom};
use crate::mcp::resolve::{ident, index, job_ts_geometry, resolve_db_conn, ResolveError, SourceRef};

/// A job's geometry source as lineage records it (ADR-031 §2).
#[derive(Debug, Clone, PartialEq)]
pub enum LineageRef {
    /// Every form MCP's grammar has: `job:`, `/scan:`, `/neb:`, `/goat:`, `/irc:`, `molecule:`, `smiles:`.
    Mcp(SourceRef),
    /// `job:<id>/mode:<k>:<±δ>` — the TS job's final geometry displaced along `.hess` column `k`
    /// (trans/rot zero modes included, `get_mode`'s `mode_index`) so that the busiest atom moves
    /// `|δ|` Å; the sign is the phase (`+` forward, `−` backward). Lineage only (F1).
    Mode { id: String, k: usize, delta_ang: f64 },
}

impl fmt::Display for LineageRef {
    /// The canonical text (§2): `k` as a decimal `usize`; δ as `{:+}` (an explicit sign, the
    /// shortest decimal that round-trips the `f64`, no exponent).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LineageRef::Mode { id, k, delta_ang } => write!(f, "job:{id}/mode:{k}:{delta_ang:+}"),
            LineageRef::Mcp(r) => match r {
                SourceRef::Job { id } => write!(f, "job:{id}"),
                SourceRef::Scan { id, k } => write!(f, "job:{id}/scan:{k}"),
                SourceRef::Neb { id, frame: crate::mcp::resolve::NebFrame::Image(k) } => write!(f, "job:{id}/neb:{k}"),
                SourceRef::Neb { id, frame: crate::mcp::resolve::NebFrame::Ts } => write!(f, "job:{id}/neb:ts"),
                SourceRef::Goat { id, k } => write!(f, "job:{id}/goat:{k}"),
                SourceRef::Irc { id, end } => write!(f, "job:{id}/irc:{}", end.text()),
                SourceRef::Molecule { id } => write!(f, "molecule:{id}"),
                SourceRef::Smiles { smiles } => write!(f, "smiles:{smiles}"),
            },
        }
    }
}

impl LineageRef {
    /// Parse a ref that must already be in canonical form: the text parses (MCP's grammar, or
    /// `job:<id>/mode:<k>:<δ>` with a finite, non-zero δ) **and** formatting the result gives the same
    /// text back. `Err` names why.
    pub fn parse_canonical(text: &str) -> Result<LineageRef, String> {
        let parsed = Self::parse_loose(text)?;
        let again = parsed.to_string();
        if again != text {
            return Err(format!("`{text}` is not in canonical form (canonical: `{again}`)"));
        }
        Ok(parsed)
    }

    /// The grammar without the canonical check.
    fn parse_loose(text: &str) -> Result<LineageRef, String> {
        // A SMILES may contain `/mode:`, so only a `job:` ref is looked at for the mode kind.
        if let Some(rest) = text.strip_prefix("job:") {
            if let Some((id, frame)) = rest.split_once('/') {
                if let Some(mode) = frame.strip_prefix("mode:") {
                    let id = ident(id)?;
                    let (k, delta) = mode
                        .split_once(':')
                        .ok_or_else(|| format!("`{text}` is not job:<id>/mode:<k>:<±δ>"))?;
                    let k = index(k)?;
                    let delta_ang: f64 = delta.parse().map_err(|_| format!("`{delta}` is not a displacement in Å"))?;
                    if !delta_ang.is_finite() || delta_ang == 0.0 {
                        return Err(format!("the displacement `{delta}` must be finite and non-zero"));
                    }
                    return Ok(LineageRef::Mode { id, k, delta_ang });
                }
            }
        }
        SourceRef::parse(text).map(LineageRef::Mcp)
    }

    /// `source_job_id = f(source_ref)` (§1): the ref's `<id>` for every job kind, `None` for a
    /// molecule or a SMILES.
    pub fn source_job_id(&self) -> Option<&str> {
        match self {
            LineageRef::Mode { id, .. } => Some(id),
            LineageRef::Mcp(r) => match r {
                SourceRef::Job { id }
                | SourceRef::Scan { id, .. }
                | SourceRef::Neb { id, .. }
                | SourceRef::Goat { id, .. }
                | SourceRef::Irc { id, .. } => Some(id),
                SourceRef::Molecule { .. } | SourceRef::Smiles { .. } => None,
            },
        }
    }
}

/// Which frame of its source job an OptTS child was seeded from (ADR-031 §4): the argument
/// `create_optts_job` requires (`source_frame`, invoke key `sourceFrame`). A tagged enum, never a
/// free-text ref, so a caller cannot write an arbitrary string: Rust builds the claimed ref from the
/// source job's id and this frame ([`SourceFrame::claim`]). Every index is 0-based, the index of the
/// array the panel took its seed from:
/// - `{"kind":"scan","k":k}` — scan point `k` (point file `k+1`), 1D or 2D (F2): the scan profile
///   sends its `tsIndex`, the 2D surface `nodeRow − 1`;
/// - `{"kind":"neb_ts"}` — the NEB job's converged TS (`neb.ts_geometry`); `{"kind":"neb_image","k":k}`
///   — MEP image `k` (no v1 caller);
/// - `{"kind":"mode","k":k,"delta_ang":δ}` — the TS job's final geometry displaced along `.hess`
///   column `k` (the Connectivity panel's `imagIdx`), `+δ` forward (child 0), `−δ` backward (child 1);
/// - `{"kind":"final"}` — the job's final geometry (no v1 caller).
///
/// Unknown fields are refused, so a misspelt `deltaAng` cannot silently become another frame.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceFrame {
    // `Final` and `NebTs` are empty struct variants, not unit variants: serde applies
    // `deny_unknown_fields` to a struct variant of an internally tagged enum but not to a unit one,
    // so `{"kind":"final","k":3}` would otherwise read as `Final` (measured by the frame test).
    Final {},
    Scan { k: usize },
    NebImage { k: usize },
    NebTs {},
    Mode { k: usize, delta_ang: f64 },
}

impl SourceFrame {
    /// The ref this frame of job `source_job_id` claims.
    pub fn claim(&self, source_job_id: &str) -> LineageRef {
        use crate::mcp::resolve::NebFrame;
        let id = source_job_id.to_string();
        match *self {
            SourceFrame::Final {} => LineageRef::Mcp(SourceRef::Job { id }),
            SourceFrame::Scan { k } => LineageRef::Mcp(SourceRef::Scan { id, k }),
            SourceFrame::NebImage { k } => LineageRef::Mcp(SourceRef::Neb { id, frame: NebFrame::Image(k) }),
            SourceFrame::NebTs {} => LineageRef::Mcp(SourceRef::Neb { id, frame: NebFrame::Ts }),
            SourceFrame::Mode { k, delta_ang } => LineageRef::Mode { id, k, delta_ang },
        }
    }
}

/// The ref a DFT re-opt child claims (§4): `job:<ensemble>/goat:<index>`. The index arrives as the
/// v15 column's `i64`; a negative one is not a 0-based index, and `Err` says so (the create writes
/// that as Unrecorded; the backfill counts it as unreadable).
pub(crate) fn reopt_claim(ensemble_job_id: &str, index: i64) -> Result<LineageRef, String> {
    let k = usize::try_from(index).map_err(|_| format!("conformer index `{index}` is not a 0-based index"))?;
    Ok(LineageRef::Mcp(SourceRef::Goat { id: ensemble_job_id.to_string(), k }))
}

/// MCP `create_job`'s stamp (§9), decided in step A: Recorded with the canonical form of the
/// `source` the model wrote. MCP runs no second resolve: the assembly's re-parse already checked the
/// input's atoms against the resolved source (`assemble::verify`), and a source that did not resolve
/// was refused (R4) before any job exists. **It never fails**, so nothing here can stop a charged
/// job: a reference that does not parse, or a ref whose canonical round-trip fails (both unreachable
/// for a source `resolve_source` parsed — pinned by a test), is Unrecorded with the reason.
pub(crate) fn mcp_source_stamp(reference: &str) -> SourceStamp {
    let parsed = match SourceRef::parse(reference) {
        Ok(r) => LineageRef::Mcp(r),
        Err(e) => return SourceStamp::unrecorded(format!("the source `{reference}` does not parse as a reference: {e}")),
    };
    SourceStamp::recorded(&parsed)
        .unwrap_or_else(|e| SourceStamp::unrecorded(format!("the source `{reference}` could not be recorded: {e}")))
}

/// The longest stored `source_note`, in bytes (§1; the L2 CHECK holds the same bound).
pub const SOURCE_NOTE_MAX_BYTES: usize = 500;

/// The three states of a job's geometry source (§1). The only value the job insert and the
/// backfill writer take (L2), so "a ref and a note both set" cannot be represented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceStamp {
    /// The job's coordinates were checked equal to the source's. Built by [`SourceStamp::recorded`],
    /// which asserts the canonical round-trip and derives `source_job_id` from the ref.
    Recorded { source_ref: String, source_job_id: Option<String> },
    /// A writer claimed a source, and it did not resolve or did not match (D4): why, at most
    /// [`SOURCE_NOTE_MAX_BYTES`].
    Unrecorded { note: String },
    /// No writer claimed a source (New Job, older jobs, file imports).
    None,
}

impl SourceStamp {
    /// A Recorded stamp for `r`: its canonical text, asserted to round-trip (`parse_canonical(text)
    /// == r`), and `source_job_id = f(r)`. A failed round-trip is a bug in our own format: an
    /// internal error, which refuses the create (§2).
    pub fn recorded(r: &LineageRef) -> Result<SourceStamp, AppError> {
        let text = r.to_string();
        match LineageRef::parse_canonical(&text) {
            Ok(back) if &back == r => {}
            Ok(back) => {
                return Err(AppError::Internal(format!(
                    "lineage ref `{text}` does not round-trip: it parses back as {back:?}, not {r:?}"
                )))
            }
            Err(e) => return Err(AppError::Internal(format!("lineage ref `{text}` does not round-trip: {e}"))),
        }
        Ok(SourceStamp::Recorded { source_job_id: r.source_job_id().map(str::to_string), source_ref: text })
    }

    /// An Unrecorded stamp, its note cut to at most [`SOURCE_NOTE_MAX_BYTES`] at a char boundary;
    /// a cut note ends in `…`, so a reader can tell it was cut.
    pub fn unrecorded(note: impl Into<String>) -> SourceStamp {
        let mut note = note.into();
        if note.len() > SOURCE_NOTE_MAX_BYTES {
            let mut end = SOURCE_NOTE_MAX_BYTES - '…'.len_utf8();
            while !note.is_char_boundary(end) {
                end -= 1;
            }
            note.truncate(end);
            note.push('…');
        }
        SourceStamp::Unrecorded { note }
    }
}

/// The three `jobs` columns a [`SourceStamp`] is written as (§1), checked at the write boundary by
/// [`SourceStamp::columns`]. `source_job_id` is the id **to write if that job exists**: both writers
/// (`commands::jobs::create_job_with_source_conn`, `backfill::write_backfilled_stamp_conn`) write it
/// through `(SELECT id FROM jobs WHERE id = ?)`, so a source deleted before the write leaves the
/// ref and a NULL id — the deleted-source state of §6, reached early (§5, §7) — never a 787.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StampColumns<'a> {
    pub source_ref: Option<&'a str>,
    pub source_job_id: Option<String>,
    pub source_note: Option<&'a str>,
}

impl SourceStamp {
    /// The columns this stamp is written as. **Every writer goes through this** (verifier LOW-1 of
    /// L1): `Recorded`'s fields are public, so a hand-built Recorded could carry a ref that is not
    /// canonical or an id that is not the ref's. Here a Recorded is accepted only if its ref passes
    /// [`LineageRef::parse_canonical`] — what [`SourceStamp::recorded`] asserts — and its
    /// `source_job_id` is `f(ref)` or `None` (§1's invariant); the id written is then **recomputed**
    /// as `f(ref)`, never taken from the caller. An Unrecorded note must be 1 to
    /// [`SOURCE_NOTE_MAX_BYTES`] bytes (the reason is never blank). Any refusal is an internal error:
    /// a bug in our own code, not a fact about the source.
    pub(crate) fn columns(&self) -> Result<StampColumns<'_>, AppError> {
        match self {
            SourceStamp::Recorded { source_ref, source_job_id } => {
                let r = LineageRef::parse_canonical(source_ref)
                    .map_err(|e| AppError::Internal(format!("refusing to write lineage ref `{source_ref}`: {e}")))?;
                let f = r.source_job_id();
                if source_job_id.is_some() && source_job_id.as_deref() != f {
                    return Err(AppError::Internal(format!(
                        "refusing to write lineage ref `{source_ref}` with source_job_id {source_job_id:?}: the ref names {f:?}"
                    )));
                }
                Ok(StampColumns { source_ref: Some(source_ref), source_job_id: f.map(str::to_string), source_note: None })
            }
            SourceStamp::Unrecorded { note } => {
                if note.is_empty() || note.len() > SOURCE_NOTE_MAX_BYTES {
                    return Err(AppError::Internal(format!(
                        "refusing to write a source note of {} bytes (1..={SOURCE_NOTE_MAX_BYTES})",
                        note.len()
                    )));
                }
                Ok(StampColumns { source_ref: None, source_job_id: None, source_note: Some(note) })
            }
            SourceStamp::None => Ok(StampColumns { source_ref: None, source_job_id: None, source_note: None }),
        }
    }
}

/// Which step of §3 turned a claim into Unrecorded: step 1 (the claimed ref did not resolve to
/// atoms) or step 2 (the atoms did not match the input). The backfill counts the two apart (§7:
/// "unreadable" and "non-match"); the stamp is the same either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefusedAt {
    Resolve,
    Compare,
}

/// Decide a derived job's [`SourceStamp`] (ADR-031 §3): resolve `claimed` to atoms on the caller's
/// connection (read-only; no lock is taken), and compare them with the `* xyz` block of `input`,
/// the text ORCA will run. `Ok(Recorded)` on a match, `Ok(Unrecorded)` with the reason otherwise —
/// a read error inside the resolver included. `Err` only when the canonical round-trip of the ref
/// to be recorded fails (a bug in our format, §2).
pub fn stamp_for(conn: &Connection, claimed: &LineageRef, input: &str) -> Result<SourceStamp, AppError> {
    stamp_for_with_step(conn, claimed, input).map(|(stamp, _)| stamp)
}

/// [`stamp_for`]'s body, also naming the step that refused (`None` on a match).
pub(crate) fn stamp_for_with_step(
    conn: &Connection,
    claimed: &LineageRef,
    input: &str,
) -> Result<(SourceStamp, Option<RefusedAt>), AppError> {
    let label = claimed.to_string();
    let atoms = match resolve_claimed(conn, claimed, &label) {
        Ok(atoms) => atoms,
        Err(note) => return Ok((SourceStamp::unrecorded(note), Some(RefusedAt::Resolve))),
    };
    match compare_with_input(input, &atoms, &label) {
        Ok(()) => Ok((SourceStamp::recorded(claimed)?, None)),
        Err(note) => Ok((SourceStamp::unrecorded(note), Some(RefusedAt::Compare))),
    }
}

/// Step 1: the atoms the claimed ref names, or the Unrecorded note.
fn resolve_claimed(conn: &Connection, claimed: &LineageRef, label: &str) -> Result<Vec<SourceAtom>, String> {
    match claimed {
        LineageRef::Mcp(SourceRef::Smiles { .. }) => Err(format!(
            "the source `{label}` is a SMILES: its 3D structure is generated, not stored, so it cannot be checked"
        )),
        LineageRef::Mcp(r) => resolve_stored(conn, r, label),
        LineageRef::Mode { id, k, delta_ang } => mode_displaced(conn, id, *k, *delta_ang, label),
    }
}

/// A DB-backed ref through MCP's resolver, on the held connection.
fn resolve_stored(conn: &Connection, r: &SourceRef, label: &str) -> Result<Vec<SourceAtom>, String> {
    let id = LineageRef::Mcp(r.clone()).source_job_id().map(str::to_string).unwrap_or_default();
    atoms_of_resolved(conn, resolve_db_conn(conn, r, label), &id, label)
}

/// The atoms of a resolver answer, or the Unrecorded note. An empty atom list is a source job that
/// did not end in success (`resolve_db_conn` reads no geometry from one).
fn atoms_of_resolved(
    conn: &Connection,
    resolved: Result<crate::mcp::classify::ResolvedSource, ResolveError>,
    id: &str,
    label: &str,
) -> Result<Vec<SourceAtom>, String> {
    let src = resolved.map_err(|e| format!("the source `{label}` does not resolve: {e}"))?;
    if src.atoms.is_empty() {
        let status = crate::commands::jobs::get_job_conn(conn, id)
            .map(|j| j.status.as_str().to_string())
            .unwrap_or_else(|e| format!("unreadable: {e}"));
        return Err(format!("source job `{id}` did not end in success (`{status}`)"));
    }
    Ok(src.atoms)
}

/// `job:<id>/mode:<k>:<δ>` (F1), recomputed here: the TS job's `final_geometry` plus
/// `(δ / vmax) · v`, where `v` is `.hess` column `k` from `mode_column` (its post-conditions: n = 3N,
/// n² entries, frequency ≠ 0, Σv² = 1) and `vmax` its largest atomic tri-vector norm
/// (`maxAtomicNorm`). The base comes from `resolve::job_ts_geometry` — the resolver's terminal-success
/// gate and element check, **without** the bare-`job:` refusal of an IRC job (ADR-029 E6): the
/// `.hess` modes belong to the job's TS, so a Connectivity child of an `OptTS Freq IRC` job resolves.
fn mode_displaced(conn: &Connection, id: &str, k: usize, delta_ang: f64, label: &str) -> Result<Vec<SourceAtom>, String> {
    use crate::mcp::tools::mode::{mode_column, outside_hess_frame};
    let base = atoms_of_resolved(conn, job_ts_geometry(conn, id, label), id, label)?;
    let results = crate::results::read_job_results(conn, id)
        .map_err(|e| format!("the source `{label}`: job `{id}`'s results do not read: {e}"))?
        .ok_or_else(|| format!("the source `{label}`: job `{id}` has no parsed results"))?;
    let f = results
        .frequencies
        .ok_or_else(|| format!("the source `{label}`: job `{id}` has no normal modes (no frequency calculation)"))?;
    let (v, _frequency) = mode_column(&f, k).map_err(|e| format!("the source `{label}`: {e}"))?;
    let base_elements: Vec<&str> = base.iter().map(|a| a.element.as_str()).collect();
    if f.elements.iter().map(String::as_str).ne(base_elements.iter().copied()) {
        return Err(format!(
            "the source `{label}`: job `{id}`'s frequencies and final geometry are not the same atom sequence"
        ));
    }
    let job = crate::commands::jobs::get_job_conn(conn, id).map_err(|e| format!("the source `{label}`: {e}"))?;
    if let Some(why) = outside_hess_frame(&job.input_content) {
        return Err(format!("the source `{label}`: {why}"));
    }
    if !delta_ang.is_finite() || delta_ang == 0.0 {
        return Err(format!("the source `{label}`: the displacement {delta_ang} Å is not finite and non-zero"));
    }
    let vmax = v.iter().map(|c| (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt()).fold(0.0, f64::max);
    if !(vmax.is_finite() && vmax > 0.0) {
        return Err(format!("the source `{label}`: mode {k} has no atomic displacement (vmax {vmax})"));
    }
    let s = delta_ang / vmax;
    Ok(base
        .into_iter()
        .zip(&v)
        .map(|(a, d)| SourceAtom {
            element: a.element,
            x_ang: a.x_ang + s * d[0],
            y_ang: a.y_ang + s * d[1],
            z_ang: a.z_ang + s * d[2],
        })
        .collect())
}

/// Step 2: the input's strict `* xyz` block against `atoms`, through the assembly's comparison.
/// Elements are case-normalised on both sides; a non-finite expected coordinate is a non-match.
fn compare_with_input(input: &str, atoms: &[SourceAtom], label: &str) -> Result<(), String> {
    let block = read_coordinate_block(input).map_err(|e| format!("the input has no readable `* xyz` block ({e})"))?;
    if let Some(i) = atoms.iter().position(|a| ![a.x_ang, a.y_ang, a.z_ang].iter().all(|c| c.is_finite())) {
        return Err(format!("atom {i} of `{label}` has a coordinate that is not a finite number"));
    }
    let got: Vec<(String, [f64; 3])> = block.rows.iter().map(|(e, x)| (normalise_element(e), *x)).collect();
    let want: Vec<(String, [f64; 3])> =
        atoms.iter().map(|a| (normalise_element(&a.element), [a.x_ang, a.y_ang, a.z_ang])).collect();
    fn as_refs(v: &[(String, [f64; 3])]) -> Vec<(&str, [f64; 3])> {
        v.iter().map(|(e, x)| (e.as_str(), *x)).collect()
    }
    check_same_atoms(&as_refs(&got), &as_refs(&want)).map_err(|m| match m {
        AtomsMismatch::Count { got, want } => format!("the input has {got} atoms, `{label}` has {want}"),
        AtomsMismatch::Element { atom, got, want } => format!("atom {atom} is {got} in the input, {want} in `{label}`"),
        AtomsMismatch::Offset { atom, element, off_ang } => format!("atom {atom} ({element}) lies {off_ang:.1e} Å from `{label}`"),
    })
}

pub(crate) mod backfill;
pub(crate) mod chain;

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod writer_tests;
