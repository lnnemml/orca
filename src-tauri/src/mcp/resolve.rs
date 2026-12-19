//! The source resolver (ADR-027 decision 4, unit M1b): a geometry reference as the model writes it
//! → M1a's [`ResolvedSource`], read through the app's own readers. Nothing here writes anything.
//!
//! | reference | geometry | charge / multiplicity |
//! |---|---|---|
//! | `job:<id>` | `results.final_geometry` (`read_job_results`) | the job's `* xyz` line, strict ([`locate_charge_mult`]) |
//! | `job:<id>/scan:<k>` | scan point k (`read_scan_geometries`; for a 2D surface, `read_scan_surface`) | the same |
//! | `job:<id>/neb:<k>` | MEP image k (`read_neb_geometries`) | the same |
//! | `job:<id>/neb:ts` | the converged TS (`results.neb.ts_geometry`) | the same |
//! | `job:<id>/goat:<k>` | ensemble member k (`read_ensemble_text`) | the same |
//! | `job:<id>/irc:F`, `/irc:B` | that direction's endpoint: the last frame of `input_IRC_F_trj.xyz` / `input_IRC_B_trj.xyz` (`parse::irc`) | the same |
//! | `job:<id>/irc:TS` | the IRC job's TS, `results.final_geometry` | the same |
//! | `molecule:<id>` | the molecule's xyz | its `charge` and `multiplicity` columns |
//! | `smiles:<s>` | the sidecar's `/smiles-to-3d`, through [`SmilesTo3d`] | the sidecar's |
//!
//! **Every `k` is 0-based**, like the atom indices the tool descriptions state: `scan:0` is ORCA's
//! `input.001.xyz`, `neb:0` the reactant end of the MEP, `goat:0` the ensemble's first member (the
//! `source_conformer_index` convention).
//!
//! **A 2D-surface node is `scan:<k>` too (ADR-031 F2).** A 2D relaxed surface stores no 1D profile,
//! so `read_scan_geometries` gives `None` for it; the scan arm then falls back to
//! `read_scan_surface`, point file `k+1` — the same `input.NNN.xyz` a 1D point `k` names — but
//! **only when the `.dat`'s first row is exactly three numbers** (`relaxscan::dat_is_2d_surface`, the
//! column helper the 1D reader's stand-down shares). A 1D scan with no stored profile (a 2-column
//! `.dat`) and a 3D one stay refused.
//!
//! **Per-source decisions (an M1a Open item).**
//! - `terminal_success`: for every job-derived source, the **parent job's** status — `Some(true)`
//!   for `completed`/`parsed`, `Some(false)` for `failed`/`cancelled`/`lost`, `None` while it is
//!   not terminal (R4 either way). A job that did not end in success has no geometry read at all.
//! - `converged`: `job:<id>` takes `ParsedResults.converged` (`Some(false)` is R4). A scan frame,
//!   a NEB image or TS, and a GOAT member are `None`: none of them is a converged optimization in
//!   P3's sense, so a Freq from one is PROPOSED.
//! - `opt_signature`: `job:<id>` whose input has an Opt-family token takes the signature of that
//!   input's header (the text outside its coordinate block), read **strictly**
//!   ([`MethodSignature::of_level_text`]): a line the grammar refuses gives `None`, never a signature
//!   with the line dropped. Every frame source is `None`.
//! - **A constrained optimization is not a stationary point** (Anton, 2026-11-19): a `job:<id>` whose
//!   `%geom` holds a `Constraints` or `Scan` sub-block, or any key beyond `Calc_Hess`, `Recalc_Hess`
//!   and `MaxIter`, has `opt_signature = None`, so a Freq from it is P3 PROPOSED. Any doubt about the
//!   `%geom` block makes it ineligible.
//!
//! **The post-condition (rule #9).** A job-derived geometry's element sequence must equal the source
//! job's own `* xyz` block, element for element. Every reader here keeps the input's atom order
//! (measured for GOAT, `wiki/orca/goat.md`; asserted for NEB, `parse/neb.rs`; the scan point files
//! and the stored final geometry are verified at parse time), so a mismatch means the wrong file
//! or a broken reader, and the source does not resolve. It is skipped only when the charge line
//! itself is unreadable, which R4 refuses anyway.
//!
//! **IRC (ADR-029 §2).** An IRC job (`is_irc`) has three geometries, and a source must name one:
//! - a bare `job:<IRC id>` is refused (R4 `IrcNeedsFrame`), here, so every caller of
//!   [`resolve_db_conn`] — `create_job`, the read tools, `stamp_for` — refuses it;
//! - `irc:TS` is the job's `final_geometry` with the job's own `converged` / `opt_signature`, as `job:`
//!   (`SourceKind::takes_job_verdict`);
//! - `irc:F|B` is the last trajectory frame, with `converged` and `opt_signature` `None` and the stored
//!   verdict in `irc_end`. Checked in order, each a named R4 problem: an `irc:` form on a job that is
//!   not an IRC (`NotAnIrcJob`); a multi-step IRC input (`IrcMultiStep`, which also refuses the bare
//!   `job:`, E8); the job's own OptTS not converged (`NotConverged`, E9); no stored verdict
//!   (`IrcVerdictMissing`, before any end-specific reason); a direction that did not run, or no
//!   trajectory file (`IrcEndAbsent`); the first-frame unit witness (`IrcUnitCheck`); the last frame
//!   equal to the TS (`IrcEndIsTs`, E10). A file not read to its end, a coordinate that is not finite,
//!   or a frame whose atoms differ from the TS's is a reader failure. Only stored data and the
//!   trajectory are read — never `output.out`.
//!
//! The mode displacement of `lineage` takes its base from [`job_ts_geometry`], the job's
//! `final_geometry` without the bare-IRC refusal (E6): the `.hess` modes are the TS's.
//!
//! **Errors.** [`resolve_db_conn`] and [`resolve_source`] return a [`ResolveError`]: a named R4
//! [`SourceProblem`], which the classifier reports as itself, or any other reason (a parse, lock or
//! read error), which it reports as `SourceProblem::Unresolved`.
//!
//! **Locking.** [`resolve_source`] locks the database only for a DB-backed reference, and never for
//! a SMILES, whose HTTP call must not hold the app's one connection.

use super::assemble::read_coordinate_block;
use super::charge_mult::{locate_charge_mult, ChargeMult};
use super::classify::{
    normalise_element, IrcAbsence, IrcEndStatus, RefusedReason, ResolvedSource, SourceAtom, SourceKind, SourceProblem,
    OPT_FAMILY,
};
use super::header::{parse_header, BlockItem, ParsedHeader, TokenKind};
use super::signature::{has_keyword, MethodSignature};
use crate::commands::jobs::{get_job_conn, read_ensemble_text};
use crate::commands::molecules::get_molecule_conn;
use crate::commands::settings::DbState;
use crate::commands::si_export::classify::{is_irc, second_job_line};
use crate::memory::{maxcore_lines, read_maxcore};
use crate::models::job::Job;
use crate::parse::irc::{read_endpoint, IrcDirection, IrcEndError, IrcEndVerdict};
use crate::parse::xyz::XyzFile;
use rusqlite::Connection;

/// The longest SMILES the resolver passes on.
pub const MAX_SMILES_CHARS: usize = 1000;

/// A NEB frame: an MEP image by index, or the converged TS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NebFrame {
    Image(usize),
    Ts,
}

/// An IRC job's three geometries (ADR-029 §2): the endpoint of the forward or backward direction,
/// or the TS. Canonical text `F`, `B`, `TS` — any other spelling is refused, never normalised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum IrcFrame {
    F,
    B,
    Ts,
}

impl IrcFrame {
    /// The canonical text after `irc:`.
    pub fn text(self) -> &'static str {
        match self {
            IrcFrame::F => "F",
            IrcFrame::B => "B",
            IrcFrame::Ts => "TS",
        }
    }

    /// The direction of an endpoint; `None` for the TS.
    pub fn direction(self) -> Option<IrcDirection> {
        match self {
            IrcFrame::F => Some(IrcDirection::F),
            IrcFrame::B => Some(IrcDirection::B),
            IrcFrame::Ts => None,
        }
    }

    /// Exactly `F`, `B` or `TS`. Anything else is an error naming the canonical spelling: the one
    /// that matches ignoring case (`irc:ts` → `irc:TS`), or all three.
    fn parse(text: &str) -> Result<IrcFrame, String> {
        let all = [IrcFrame::F, IrcFrame::B, IrcFrame::Ts];
        if let Some(f) = all.into_iter().find(|f| f.text() == text) {
            return Ok(f);
        }
        Err(match all.into_iter().find(|f| f.text().eq_ignore_ascii_case(text)) {
            Some(f) => format!("`irc:{text}` is not canonical; write `irc:{}`", f.text()),
            None => format!("`irc:{text}` is not an IRC geometry; write `irc:F`, `irc:B` or `irc:TS`"),
        })
    }
}

/// A parsed geometry reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceRef {
    Job { id: String },
    Scan { id: String, k: usize },
    Neb { id: String, frame: NebFrame },
    Goat { id: String, k: usize },
    Irc { id: String, end: IrcFrame },
    Molecule { id: String },
    Smiles { smiles: String },
}

/// Why a source did not resolve (ADR-029 §1): a named R4 problem, which the classifier reports as
/// itself and the read tools render through [`RefusedReason::message`], or any other reason (a parse,
/// lock or read error), which the classifier reports as [`SourceProblem::Unresolved`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    Problem(SourceProblem),
    Other(String),
}

impl ResolveError {
    /// The R4 problem this error is.
    pub fn problem(&self) -> SourceProblem {
        match self {
            ResolveError::Problem(p) => p.clone(),
            ResolveError::Other(why) => SourceProblem::Unresolved(why.clone()),
        }
    }
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::Problem(p) => f.write_str(&RefusedReason::Source(p.clone()).message()),
            ResolveError::Other(why) => f.write_str(why),
        }
    }
}

/// Every reader error the resolver passes on as text is `Other`.
impl From<String> for ResolveError {
    fn from(why: String) -> Self {
        ResolveError::Other(why)
    }
}

impl From<&str> for ResolveError {
    fn from(why: &str) -> Self {
        ResolveError::Other(why.to_string())
    }
}

/// An index `k`: ASCII digits only (no sign, no space), within `usize`. Shared with
/// `lineage::LineageRef::parse_canonical`, which adds the canonical-form check on top.
pub(crate) fn index(s: &str) -> Result<usize, String> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("`{s}` is not a 0-based index"));
    }
    s.parse().map_err(|_| format!("`{s}` is out of range"))
}

/// An id: non-empty, printable ASCII, no `/` and no whitespace. Shared with
/// `lineage::LineageRef::parse_canonical`.
pub(crate) fn ident(s: &str) -> Result<String, String> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_graphic() && b != b'/') {
        return Err(format!("`{s}` is not an id"));
    }
    Ok(s.to_string())
}

impl SourceRef {
    /// Parse a reference. Anything outside the seven forms is an error naming the forms.
    pub fn parse(reference: &str) -> Result<SourceRef, String> {
        // A SMILES may hold `/` (a double-bond direction), so it is matched first and whole.
        if let Some(smiles) = reference.strip_prefix("smiles:") {
            if smiles.is_empty() || smiles.chars().count() > MAX_SMILES_CHARS || !smiles.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(format!(
                    "a SMILES is 1 to {MAX_SMILES_CHARS} printable ASCII characters with no space"
                ));
            }
            return Ok(SourceRef::Smiles { smiles: smiles.to_string() });
        }
        if let Some(id) = reference.strip_prefix("molecule:") {
            return Ok(SourceRef::Molecule { id: ident(id)? });
        }
        let forms = "job:<id>, job:<id>/scan:<k>, job:<id>/neb:<k|ts>, job:<id>/goat:<k>, job:<id>/irc:<F|B|TS>, molecule:<id>, smiles:<s>";
        let Some(rest) = reference.strip_prefix("job:") else {
            return Err(format!("`{reference}` is not a source reference ({forms})"));
        };
        let (id, frame) = match rest.split_once('/') {
            None => return Ok(SourceRef::Job { id: ident(rest)? }),
            Some((id, frame)) => (ident(id)?, frame),
        };
        if let Some(k) = frame.strip_prefix("scan:") {
            Ok(SourceRef::Scan { id, k: index(k)? })
        } else if let Some(k) = frame.strip_prefix("goat:") {
            Ok(SourceRef::Goat { id, k: index(k)? })
        } else if let Some(k) = frame.strip_prefix("neb:") {
            let frame = if k == "ts" { NebFrame::Ts } else { NebFrame::Image(index(k)?) };
            Ok(SourceRef::Neb { id, frame })
        } else if let Some(end) = frame.strip_prefix("irc:") {
            Ok(SourceRef::Irc { id, end: IrcFrame::parse(end)? })
        } else {
            Err(format!("`{reference}` is not a source reference ({forms})"))
        }
    }
}

/// What the sidecar's `/smiles-to-3d` returns, as far as the resolver reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmilesStructure {
    /// Standard xyz text (count, comment, rows), Å.
    pub xyz: String,
    pub charge: i64,
    pub multiplicity: i64,
    pub num_atoms: usize,
}

/// The seam to the sidecar's `POST /smiles-to-3d`. Production (Part B / M3) calls it over HTTP with
/// `ureq`; the tests hand in a stub, so no test needs a running sidecar.
pub trait SmilesTo3d {
    fn smiles_to_3d(&self, smiles: &str) -> Result<SmilesStructure, String>;
}

/// The atoms of an xyz frame, in Å (the xyz format's unit, rule #11).
fn atoms_of(elements: Vec<String>, xyz: Vec<[f64; 3]>) -> Vec<SourceAtom> {
    elements
        .into_iter()
        .zip(xyz)
        .map(|(element, [x, y, z])| SourceAtom { element, x_ang: x, y_ang: y, z_ang: z })
        .collect()
}

/// The first frame of a standard xyz text.
fn first_frame_of(text: &str, what: &str) -> Result<Vec<SourceAtom>, String> {
    let xyz = XyzFile::parse(text).map_err(|e| format!("{what}: {e}"))?;
    let (elements, coords) = xyz.first_frame().ok_or_else(|| format!("{what} has no atoms"))?;
    Ok(atoms_of(elements, coords))
}

/// The header of a job's input: the text outside its coordinate block. The app's own `%maxcore <n>`
/// directive (no `end`, o26) is set aside first, by the memory preflight's own locator and only when
/// it reads cleanly; the header grammar would otherwise read it as a block that never closes. `Err`
/// when the coordinate block or the `%maxcore` line does not read cleanly.
pub(crate) fn header_of_input(input: &str) -> Result<String, HeaderOfInputError> {
    Ok(outside_lines(input)?.into_iter().flatten().collect::<Vec<_>>().join("\n"))
}

/// The same header with every set-aside line (the coordinate block, the app's `%maxcore`) blanked
/// rather than removed, so a line number in it is the input's own line number.
pub(crate) fn header_of_input_in_place(input: &str) -> Result<String, HeaderOfInputError> {
    Ok(outside_lines(input)?.into_iter().map(|l| l.unwrap_or("")).collect::<Vec<_>>().join("\n"))
}

/// Why an input's header cannot be separated from its coordinate block, as a kind and a line:
/// **never the source text** (it reaches the model through `get_job` and the grant editor).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum HeaderOfInputError {
    #[error("the coordinate block: {0}")]
    CoordinateBlock(super::assemble::CoordinateBlockError),
    #[error("the %maxcore line does not read as `%maxcore <positive integer>`, or there are two")]
    Maxcore,
}

/// Each input line: `Some(text)` outside the coordinate block and the `%maxcore` line, `None` inside.
fn outside_lines(input: &str) -> Result<Vec<Option<&str>>, HeaderOfInputError> {
    let block = read_coordinate_block(input).map_err(HeaderOfInputError::CoordinateBlock)?;
    read_maxcore(input).map_err(|_| HeaderOfInputError::Maxcore)?;
    let lines: Vec<&str> = input.lines().collect();
    let maxcore = maxcore_lines(&lines);
    Ok(lines
        .iter()
        .enumerate()
        .map(|(i, l)| ((i < block.header_line || i > block.closer_line) && !maxcore.contains(&i)).then_some(*l))
        .collect())
}

/// The optimization signature of a source job's input: the signature of its header
/// ([`header_of_input`]) read strictly, when that header has an Opt-family token (C4). `None` when
/// there is no Opt token, or when the block, the `%maxcore` line or the header does not read cleanly
/// (P3 then fails closed).
fn opt_signature_of(input: &str) -> Option<MethodSignature> {
    let outside = header_of_input(input).ok()?;
    let header = parse_header(&outside);
    if !has_keyword(&header, &OPT_FAMILY) || !geom_leaves_a_stationary_point(&header) {
        return None;
    }
    MethodSignature::of_level_text(&outside).ok()
}

/// The `%geom` keys that do not change what an optimization converges to: how the first Hessian is
/// made and how many cycles may run. Values of these keys are `true`/`false` or an integer.
const STATIONARY_GEOM_KEYS: [&str; 3] = ["calc_hess", "recalc_hess", "maxiter"];

/// Anton's decision (2026-11-19): **a constrained optimization is not a stationary point**, so its
/// geometry is not "a converged optimization" for P3. True only when every `%geom` block holds
/// nothing but [`STATIONARY_GEOM_KEYS`] and their `true`/`false`/integer values. A `Constraints` or
/// `Scan` sub-block, or any other key (`OptimizeHydrogens`, a fragment option, anything unrecognised),
/// makes the source ineligible: any doubt about the `%geom` block is not eligible (fail closed).
/// Shared with the profile table's member qualification (`profile.rs`, ADR-032 §2.1).
pub(crate) fn geom_leaves_a_stationary_point(header: &ParsedHeader) -> bool {
    header.blocks.iter().filter(|b| b.name == "geom").all(|b| {
        b.items.iter().all(|item| match item {
            BlockItem::SubBlock(_) => false,
            BlockItem::Token(t) => {
                let w = t.text.to_ascii_lowercase();
                t.kind == TokenKind::Word
                    && (STATIONARY_GEOM_KEYS.contains(&w.as_str())
                        || w == "true"
                        || w == "false"
                        || (!w.is_empty() && w.bytes().all(|c| c.is_ascii_digit())))
            }
        })
    })
}

/// Rule #9: the geometry's element sequence equals the source job's own `* xyz` block.
fn check_elements(job: &Job, atoms: &[SourceAtom], label: &str) -> Result<(), String> {
    let block = read_coordinate_block(&job.input_content)
        .map_err(|e| format!("{label}: the source job's coordinate block is unreadable: {e}"))?;
    if block.rows.len() != atoms.len() {
        return Err(format!(
            "{label}: {} atoms, but the source job's input has {}",
            atoms.len(),
            block.rows.len()
        ));
    }
    for (i, ((el, _), a)) in block.rows.iter().zip(atoms).enumerate() {
        if normalise_element(el) != normalise_element(&a.element) {
            return Err(format!("{label}: atom {i} is {}, but the source job's input has {el}", a.element));
        }
    }
    Ok(())
}

/// The point geometries of a 2D relaxed surface (ADR-031 F2), in point-file order, or `None` when
/// the job's `.dat` is absent or is not a 2D surface. The gate is the `.dat`'s column count, not the
/// `.dat` existing (which is all `read_scan_surface` checks): without it, a 1D scan whose stored
/// profile is missing would start resolving here.
fn surface_frames(dir: Option<&str>) -> Result<Option<Vec<crate::results::ScanGeometry>>, String> {
    let Some(d) = dir else { return Ok(None) };
    let dat = std::path::Path::new(d).join("input.relaxscanact.dat");
    if !dat.exists() || !crate::parse::relaxscan::dat_is_2d_surface(&dat).map_err(|e| e.to_string())? {
        return Ok(None);
    }
    Ok(crate::results::read_scan_surface(dir).map_err(|e| e.to_string())?.map(|s| s.geometries))
}

/// The geometry a job-derived reference names, other than an IRC end ([`irc_end_geometry`]).
/// Called only for a job that ended in success.
fn job_geometry(conn: &Connection, job: &Job, r: &SourceRef) -> Result<Vec<SourceAtom>, String> {
    let id = job.id.as_str();
    let dir = job.job_dir.as_deref();
    let err = |e: crate::error::AppError| e.to_string();
    match r {
        // `irc:TS` is the IRC job's `final_geometry`, which is its TS (measured, `wiki/orca/irc.md`).
        SourceRef::Job { .. } | SourceRef::Irc { end: IrcFrame::Ts, .. } => {
            let results = crate::results::read_job_results(conn, id).map_err(err)?;
            let g = results.ok_or_else(|| format!("job {id} has no parsed results"))?.final_geometry;
            Ok(atoms_of(g.elements, g.xyz_angstrom))
        }
        SourceRef::Scan { k, .. } => {
            let frames = match crate::results::read_scan_geometries(conn, id, dir).map_err(err)? {
                Some(frames) => frames,
                None => surface_frames(dir)?.ok_or_else(|| format!("job {id} is not a relaxed scan with stored points"))?,
            };
            let n = frames.len();
            let f = frames.into_iter().nth(*k).ok_or_else(|| format!("job {id} has scan points 0..{n}, not {k}"))?;
            Ok(atoms_of(f.elements, f.xyz_angstrom))
        }
        SourceRef::Neb { frame: NebFrame::Ts, .. } => {
            let results = crate::results::read_job_results(conn, id).map_err(err)?;
            let neb = results.and_then(|r| r.neb).ok_or_else(|| format!("job {id} is not a parsed NEB run"))?;
            Ok(atoms_of(neb.ts_geometry.elements, neb.ts_geometry.xyz_angstrom))
        }
        SourceRef::Neb { frame: NebFrame::Image(k), .. } => {
            let images = crate::results::read_neb_geometries(conn, id, dir)
                .map_err(err)?
                .ok_or_else(|| format!("job {id} has no NEB band"))?;
            let n = images.len();
            let f = images.into_iter().nth(*k).ok_or_else(|| format!("job {id} has NEB images 0..{n}, not {k}"))?;
            Ok(atoms_of(f.elements, f.xyz_angstrom))
        }
        SourceRef::Goat { k, .. } => {
            let text = read_ensemble_text(id, dir).map_err(err)?;
            if text.is_empty() {
                return Err(format!("job {id} has no GOAT ensemble"));
            }
            let frames = XyzFile::parse(&text).map_err(|e| format!("job {id}'s ensemble: {e}"))?.frames_witness();
            let n = frames.len();
            let (elements, coords, _) =
                frames.into_iter().nth(*k).ok_or_else(|| format!("job {id} has ensemble members 0..{n}, not {k}"))?;
            Ok(atoms_of(elements, coords))
        }
        SourceRef::Irc { end, .. } => Err(format!("`irc:{}` is an IRC end, read by its own reader", end.text())),
        SourceRef::Molecule { .. } | SourceRef::Smiles { .. } => Err("not a job reference".into()),
    }
}

/// An IRC end (`irc:F` / `irc:B`, ADR-029 §2): the last frame of the direction's trajectory and its
/// stored verdict. Only stored data and the trajectory are read; `output.out` never is. In order:
/// the job's own optimization must not have failed (`NotConverged`, the stored `converged` of a
/// `! OptTS IRC`, E9), the stored verdict must exist (`IrcVerdictMissing`, before any end-specific
/// reason), the direction must have run (`IrcEndAbsent`), its trajectory must be in the job
/// directory (`IrcEndAbsent`), and the reader's post-conditions against the TS (`final_geometry`)
/// must hold — the first-frame unit witness (`IrcUnitCheck`), the last frame not the TS
/// (`IrcEndIsTs`, E10), and, as reader failures, the whole file read, every coordinate finite, the
/// atom count and order. Whether a non-converged end may be used is the classifier's, which has the
/// header.
fn irc_end_geometry(
    conn: &Connection,
    job: &Job,
    end: IrcDirection,
) -> Result<(Vec<SourceAtom>, IrcEndStatus), ResolveError> {
    let id = job.id.as_str();
    let results = crate::results::read_job_results(conn, id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("job {id} has no parsed results"))?;
    // E9: the ends of an OptTS that did not converge are refused, as `irc:TS` is.
    if results.converged == Some(false) {
        return Err(ResolveError::Problem(SourceProblem::NotConverged));
    }
    let summary =
        results.irc.ok_or(ResolveError::Problem(SourceProblem::IrcVerdictMissing { parser_version: results.parser_version }))?;
    let verdict = summary.of(end);
    if verdict == IrcEndVerdict::Absent {
        return Err(ResolveError::Problem(SourceProblem::IrcEndAbsent { end, why: IrcAbsence::NotRun }));
    }
    let dir = job.job_dir.as_deref().ok_or_else(|| format!("job {id} has no job directory"))?;
    let ts = &results.final_geometry;
    let point = read_endpoint(std::path::Path::new(dir), end, &ts.elements, &ts.xyz_angstrom).map_err(|e| match e {
        IrcEndError::Absent { .. } => ResolveError::Problem(SourceProblem::IrcEndAbsent { end, why: IrcAbsence::NoTrajectory }),
        IrcEndError::UnitCheck { ratio } => {
            ResolveError::Problem(SourceProblem::IrcUnitCheck { end, ratio: ratio.map(|r| format!("{r:.4}")) })
        }
        IrcEndError::EndIsTs { max_delta } => {
            ResolveError::Problem(SourceProblem::IrcEndIsTs { end, max_delta: format!("{max_delta:.2e}") })
        }
        other => ResolveError::Other(format!("job {id}'s IRC {} end: {other}", end.letter())),
    })?;
    Ok((atoms_of(point.elements, point.xyz_angstrom), IrcEndStatus { end, verdict }))
}

fn job_kind(r: &SourceRef) -> Option<(&str, SourceKind)> {
    match r {
        SourceRef::Job { id } => Some((id, SourceKind::Job)),
        SourceRef::Scan { id, .. } => Some((id, SourceKind::ScanFrame)),
        SourceRef::Neb { id, .. } => Some((id, SourceKind::NebImage)),
        SourceRef::Goat { id, .. } => Some((id, SourceKind::GoatMember)),
        SourceRef::Irc { id, end: IrcFrame::Ts } => Some((id, SourceKind::IrcTs)),
        SourceRef::Irc { id, .. } => Some((id, SourceKind::IrcEnd)),
        SourceRef::Molecule { .. } | SourceRef::Smiles { .. } => None,
    }
}

/// Resolve a DB-backed reference (every form but `smiles:`) on the caller's connection.
pub(crate) fn resolve_db_conn(conn: &Connection, r: &SourceRef, label: &str) -> Result<ResolvedSource, ResolveError> {
    if let SourceRef::Molecule { id } = r {
        let m = get_molecule_conn(conn, id).map_err(|e| e.to_string())?;
        return Ok(ResolvedSource {
            kind: SourceKind::Molecule,
            label: label.to_string(),
            atoms: first_frame_of(&m.xyz, &format!("molecule {id}"))?,
            charge_mult: Ok(ChargeMult { charge: i64::from(m.charge), multiplicity: i64::from(m.multiplicity) }),
            terminal_success: None,
            converged: None,
            opt_signature: None,
            irc_end: None,
        });
    }
    let Some((id, _)) = job_kind(r) else {
        return Err("a SMILES is resolved through the sidecar, not the database".into());
    };
    let job = get_job_conn(conn, id).map_err(|e| e.to_string())?;
    // An IRC job has three geometries, and the form must fit the job (ADR-029 §2, E3); a multi-step
    // IRC job names none of them (E8).
    let irc = is_irc(&job.input_content);
    match r {
        SourceRef::Irc { end, .. } if !irc => {
            return Err(ResolveError::Problem(SourceProblem::NotAnIrcJob { form: *end }));
        }
        SourceRef::Job { .. } | SourceRef::Irc { .. } if irc => {
            if let Some(at) = second_job_line(&job.input_content) {
                return Err(ResolveError::Problem(SourceProblem::IrcMultiStep { line: at + 1 }));
            }
            if let SourceRef::Job { id } = r {
                return Err(ResolveError::Problem(SourceProblem::IrcNeedsFrame { id: id.clone() }));
            }
        }
        _ => {}
    }
    resolve_job_derived(conn, &job, r, label)
}

/// The job's own `final_geometry` as a `job:` source — its terminal-success gate, its element check,
/// its `converged` and `opt_signature` — **without** the bare-IRC refusal of [`resolve_db_conn`]
/// (ADR-029 E6). For an IRC job it is the TS, the value `irc:TS` gives. Internal: the base of
/// `lineage`'s mode displacement, whose `.hess` modes belong to that TS. Never a source form.
pub(crate) fn job_ts_geometry(conn: &Connection, id: &str, label: &str) -> Result<ResolvedSource, ResolveError> {
    let job = get_job_conn(conn, id).map_err(|e| e.to_string())?;
    resolve_job_derived(conn, &job, &SourceRef::Job { id: id.to_string() }, label)
}

/// A job-derived reference on a job already read and whose form fits it.
fn resolve_job_derived(conn: &Connection, job: &Job, r: &SourceRef, label: &str) -> Result<ResolvedSource, ResolveError> {
    let Some((_, kind)) = job_kind(r) else {
        return Err("not a job reference".into());
    };
    let charge_mult = locate_charge_mult(&job.input_content);
    let terminal_success = job.status.is_terminal().then(|| job.status.is_terminal_success());

    // A job that did not end in success has no geometry read: R4 refuses it on its status.
    let mut source = ResolvedSource {
        kind,
        label: label.to_string(),
        atoms: Vec::new(),
        charge_mult,
        terminal_success,
        converged: None,
        opt_signature: None,
        irc_end: None,
    };
    if terminal_success != Some(true) {
        return Ok(source);
    }
    let irc_direction = match r {
        SourceRef::Irc { end, .. } => end.direction(),
        _ => None,
    };
    match irc_direction {
        Some(direction) => {
            let (atoms, status) = irc_end_geometry(conn, job, direction)?;
            source.atoms = atoms;
            source.irc_end = Some(status);
        }
        None => source.atoms = job_geometry(conn, job, r)?,
    }
    if source.charge_mult.is_ok() {
        check_elements(job, &source.atoms, label)?;
    }
    // Only the job's own final geometry carries its optimization verdict (`takes_job_verdict`):
    // `job:` and `irc:TS`. Every frame — an IRC end included — keeps `None`, so P3 still fires.
    if kind.takes_job_verdict() {
        source.converged = crate::results::read_job_results(conn, &job.id).map_err(|e| e.to_string())?.and_then(|r| r.converged);
        source.opt_signature = opt_signature_of(&job.input_content);
    }
    Ok(source)
}

/// Resolve a SMILES through the sidecar seam. The returned atom count must match the reply's
/// `num_atoms` (rule #9).
pub(crate) fn resolve_smiles(smiles: &str, sidecar: &dyn SmilesTo3d, label: &str) -> Result<ResolvedSource, String> {
    let s = sidecar.smiles_to_3d(smiles)?;
    let atoms = first_frame_of(&s.xyz, "the sidecar's structure")?;
    if atoms.len() != s.num_atoms {
        return Err(format!("the sidecar reported {} atoms and sent {}", s.num_atoms, atoms.len()));
    }
    Ok(ResolvedSource {
        kind: SourceKind::Smiles,
        label: label.to_string(),
        atoms,
        charge_mult: Ok(ChargeMult { charge: s.charge, multiplicity: s.multiplicity }),
        terminal_success: None,
        converged: None,
        opt_signature: None,
        irc_end: None,
    })
}

/// Resolve `reference` (ADR-027 decision 4). `Err` holds why it did not resolve; the classifier
/// turns it into R4 (a named problem as itself, anything else as `Unresolved`). The database is
/// locked only for a DB-backed reference, and never across the sidecar call.
pub fn resolve_source(db: &DbState, reference: &str, sidecar: &dyn SmilesTo3d) -> Result<ResolvedSource, ResolveError> {
    let r = SourceRef::parse(reference)?;
    if let SourceRef::Smiles { smiles } = &r {
        return Ok(resolve_smiles(smiles, sidecar, reference)?);
    }
    let conn = db.lock().map_err(|e| e.to_string())?;
    resolve_db_conn(&conn, &r, reference)
}
