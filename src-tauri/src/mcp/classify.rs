//! `classify_mcp_job` (ADR-027 decision 3): every `create_job` ends in exactly one of REFUSED,
//! PROPOSED or SUBMITTED, chosen here from plain data. **Precedence:** the REFUSED rows R1–R9 are
//! checked first, and any match gives `Refused` with every matching R reason; then the PROPOSED
//! rows P1–P5, and any match gives `Proposed` with every matching P reason; else `Submitted`.
//!
//! **It fails closed.** A grammar the parser does not recognise is R1; a key it does not know is
//! P2; a source whose terminal state is unknown is R4; a grant that cannot be shown to cover the
//! job is P5. Nothing reaches `Submitted` by default.

use serde::Serialize;

use super::allowlist::{
    allowlist_findings, constraint_entries, docker_list_entries, is_recorded_index_form, parse_index, DockerList,
    DockerListEntry, P2Finding,
};
use super::charge_mult::{ChargeMult, ChargeMultError};
use super::header::{BlockItem, ParsedHeader, TokenKind, Violation};
use super::resolve::{IrcFrame, ResolveError};
use super::signature::{has_keyword, is_pal_token, method_signature, MethodSignature};
use crate::parse::elements::z_of;
use crate::parse::irc::{IrcDirection, IrcEndVerdict};

/// R8's cap: open MCP proposals beyond which `create_job` is refused.
pub const MAX_OPEN_PROPOSALS: u32 = 50;

/// The Opt-family tokens (C4): exactly `RELAXED_SCAN_OPT_KEYWORDS` of `src/scene/scan.ts`, the
/// keywords a run measured to drive a relaxed scan. R7 needs one for a scan; P3 treats a job with
/// one as an optimization, not a frequency job. Anything else (NORMALOPT, COPT, OPTH …) is not Opt.
pub const OPT_FAMILY: [&str; 5] = ["opt", "optts", "tightopt", "verytightopt", "looseopt"];

/// The frequency tokens of P3. ADR-027 names `Freq` and `NumFreq`; `AnFreq` is added because it is
/// a frequency calculation too and adding it can only send a job to Anton.
pub const FREQ_TYPE: [&str; 3] = ["freq", "numfreq", "anfreq"];

/// The NEB-family tokens of R9 (C11).
pub const NEB_FAMILY: [&str; 3] = ["neb", "neb-ts", "neb-ci"];

/// Where the geometry comes from (ADR-027 decision 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SourceKind {
    Job,
    ScanFrame,
    NebImage,
    GoatMember,
    Molecule,
    Smiles,
    /// `job:<id>/irc:F` or `/irc:B`: the last frame of that direction's IRC trajectory (ADR-029 §2).
    IrcEnd,
    /// `job:<id>/irc:TS`: the IRC job's `final_geometry`, its TS (ADR-029 §2, E3).
    IrcTs,
}

impl SourceKind {
    /// True for a geometry taken from a job's results (the job's terminal state matters).
    pub fn is_job_derived(self) -> bool {
        matches!(
            self,
            SourceKind::Job
                | SourceKind::ScanFrame
                | SourceKind::NebImage
                | SourceKind::GoatMember
                | SourceKind::IrcEnd
                | SourceKind::IrcTs
        )
    }

    /// True for the kinds that ARE the job's own final geometry — `job:<id>` and `job:<id>/irc:TS`
    /// (ADR-029 §1) — and so carry the job's `converged` and `opt_signature`: the resolver sets the
    /// two only for these, and P3 credits a converged optimization only to these. Every frame kind
    /// (a scan point, a NEB image, a GOAT member, an IRC end) is `false`: none is the stationary point
    /// of the job's optimization, so a Freq from one stays P3 PROPOSED and is never waved through by
    /// the parent job's signature.
    pub fn takes_job_verdict(self) -> bool {
        matches!(self, SourceKind::Job | SourceKind::IrcTs)
    }
}

/// One source atom. Coordinates in Å (rule #11).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceAtom {
    pub element: String,
    pub x_ang: f64,
    pub y_ang: f64,
    pub z_ang: f64,
}

/// A geometry source the resolver (M1b) has read.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSource {
    pub kind: SourceKind,
    /// The reference as the model wrote it, e.g. `job:<id>/scan:3`.
    pub label: String,
    pub atoms: Vec<SourceAtom>,
    /// From the source job's `* xyz` line (C1), a molecule's columns, or the sidecar.
    pub charge_mult: Result<ChargeMult, ChargeMultError>,
    /// For a job-derived source: did the job end successfully? `None` = not a job, or unknown.
    pub terminal_success: Option<bool>,
    /// The optimization verdict (`results.rs` `converged`): `None` = not an optimization.
    pub converged: Option<bool>,
    /// The method signature of the source job, when it was an optimization.
    pub opt_signature: Option<MethodSignature>,
    /// For an IRC end (`irc:F` / `irc:B`): which direction and how ORCA ended it (the stored
    /// `ParsedResults.irc`). The classifier checks it against the header (R4
    /// `IrcEndNotConverged`), which only it has. `None` for every other kind.
    pub irc_end: Option<IrcEndStatus>,
}

/// An IRC end's direction and its stored verdict (ADR-029 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct IrcEndStatus {
    pub end: IrcDirection,
    pub verdict: IrcEndVerdict,
}

/// Where the job is to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Target {
    Local,
    Server { profile_id: String },
}

/// The memory preflight's verdict for the target after the app's `%maxcore` (C8), computed by M1b
/// before step A.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum MemoryVerdict {
    Fits,
    /// The RAM or the disk check warns.
    Warns,
    /// The target's memory facts are unknown.
    Unknown,
}

/// The state of the newest grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum GrantStatus {
    Active,
    Expired,
    Revoked,
}

/// The grant and its counters, read in step A (ADR-027 decision 5).
#[derive(Debug, Clone, PartialEq)]
pub struct GrantSnapshot {
    pub status: GrantStatus,
    pub targets: Vec<Target>,
    pub levels: Vec<MethodSignature>,
    pub charged_jobs: u32,
    pub max_jobs: u32,
    /// Non-terminal jobs with a non-null `grant_id`, under any grant.
    pub in_flight: u32,
    pub max_in_flight: u32,
}

/// Everything the classifier reads. Plain data; no I/O.
#[derive(Debug, Clone)]
pub struct ClassifyInput<'a> {
    pub header: &'a ParsedHeader,
    /// `Err` holds why the reference did not resolve: a named R4 problem, or any other reason.
    pub source: &'a Result<ResolvedSource, ResolveError>,
    pub target: &'a Target,
    pub memory: MemoryVerdict,
    /// `None` when no grant exists at all.
    pub grant: Option<&'a GrantSnapshot>,
    pub open_proposals: u32,
}

/// Why the source cannot be chained from (R4). Every variant holds only `Eq` data (a ratio is held
/// as its text, `{:.4}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum SourceProblem {
    Unresolved(String),
    NotTerminalSuccess,
    TerminalStateUnknown,
    NotConverged,
    NoAtoms,
    ChargeMultUnreadable(ChargeMultError),
    /// An IRC end ORCA stopped at its maximum iterations, or with no banner, as the source of a job
    /// that is not Opt-family (ADR-029 §2). Raised by the classifier, which has the header.
    IrcEndNotConverged { end: IrcDirection, verdict: IrcEndVerdict },
    /// An IRC direction that did not run, or whose trajectory file is not in the job directory.
    IrcEndAbsent { end: IrcDirection, why: IrcAbsence },
    /// A bare `job:<id>` of an IRC job: it has three geometries, and one must be named (E3).
    IrcNeedsFrame { id: String },
    /// The trajectory's first frame against the TS: a median distance ratio outside [0.92, 1.08]
    /// (the text, `{:.4}`), or `None` when no TS pair is longer than 0.9 Å.
    IrcUnitCheck { end: IrcDirection, ratio: Option<String> },
    /// An IRC job whose stored `irc` verdict is `None`; the text depends on the stored parser version.
    IrcVerdictMissing { parser_version: u32 },
    /// An `irc:` form on a job that is not an IRC run.
    NotAnIrcJob { form: IrcFrame },
    /// An IRC job whose input holds a second job (a `$new_job` line, at 1-based `line`): which step
    /// the stored TS and trajectories belong to is unmeasured, so none is named (ADR-029 E8).
    IrcMultiStep { line: usize },
    /// The last trajectory frame is the TS: every interatomic distance within 1e-3 Å of the TS's (the
    /// max |Δd|, as text `{:.2e}`) (ADR-029 E10).
    IrcEndIsTs { end: IrcDirection, max_delta: String },
}

/// Why an IRC end is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum IrcAbsence {
    /// The stored verdict is `Absent`: the output has no heading for the direction.
    NotRun,
    /// The direction's `_trj.xyz` is not in the job directory.
    NoTrajectory,
}

impl SourceProblem {
    /// The reason for a human (and the model): the text of `RefusedReason::Source(self)`, and of a
    /// resolver error the read tools refuse with.
    pub fn message(&self) -> String {
        match self {
            SourceProblem::Unresolved(why) => format!("the source does not resolve: {why}"),
            SourceProblem::NotTerminalSuccess => "the source job did not finish successfully".into(),
            SourceProblem::TerminalStateUnknown => "the source job's final state is unknown".into(),
            SourceProblem::NotConverged => "the source optimization did not converge".into(),
            SourceProblem::NoAtoms => "the source has no atoms".into(),
            // A kind and a line, never the source's `* xyz` text: `ChargeMultError`'s `Display`
            // quotes the line, and this message reaches the model and the audit log (M3a; the
            // M2b verifier's F8).
            SourceProblem::ChargeMultUnreadable(e) => {
                format!("source charge/multiplicity unreadable: {}", e.kind_and_line())
            }
            SourceProblem::IrcEndNotConverged { end, verdict } => {
                let why = match verdict {
                    IrcEndVerdict::MaxIterations => "ORCA stopped it at its maximum number of iterations",
                    IrcEndVerdict::Unknown => "its output has the direction's heading but no IRC verdict banner",
                    // Not raised for these two; stated plainly if a caller builds one.
                    IrcEndVerdict::Converged => "its verdict is converged",
                    IrcEndVerdict::Absent => "the direction did not run",
                };
                format!(
                    "the IRC {} end is not converged ({why}), so it is not a minimum; it is a source only for an \
                     Opt-family job (Opt, OptTS, TightOpt, VeryTightOpt, LooseOpt), which finishes the descent",
                    end.letter()
                )
            }
            SourceProblem::IrcEndAbsent { end, why } => match why {
                IrcAbsence::NotRun => format!(
                    "the IRC job ran no {} direction: its output has no `{}` heading",
                    end.letter(),
                    if *end == IrcDirection::F { "FORWARD IRC" } else { "BACKWARD IRC" }
                ),
                IrcAbsence::NoTrajectory => {
                    format!("the IRC {} end has no trajectory: `{}` is not in the job directory", end.letter(), end.trj_file_name())
                }
            },
            SourceProblem::IrcNeedsFrame { id } => format!(
                "an IRC job has three geometries; name one: `job:{id}/irc:F`, `job:{id}/irc:B` or `job:{id}/irc:TS`"
            ),
            SourceProblem::IrcUnitCheck { end, ratio } => match ratio {
                Some(r) => format!(
                    "the IRC {} trajectory fails its unit check: the first frame's interatomic distances are {r}× the TS's, \
                     outside [0.92, 1.08] (≈1.889 or ≈0.529 is the Bohr↔Å signature of a missed conversion)",
                    end.letter()
                ),
                None => format!(
                    "the IRC {} trajectory's unit cannot be checked: no interatomic distance of the TS is longer than 0.9 Å",
                    end.letter()
                ),
            },
            SourceProblem::IrcVerdictMissing { parser_version } => {
                if *parser_version < 8 {
                    format!("the IRC job has no stored IRC verdict (parser v{parser_version}): parsed before v8 — re-parse this job")
                } else {
                    "the IRC job has no stored IRC verdict: its output could not be read at parse".into()
                }
            }
            SourceProblem::NotAnIrcJob { form } => format!(
                "`irc:{}` names a geometry of an IRC run, but the job is not one (no `IRC` keyword and no `%irc` block)",
                form.text()
            ),
            SourceProblem::IrcMultiStep { line } => format!(
                "the IRC job's input holds a second job (a `$` line at line {line}): which step its TS and trajectories \
                 belong to is not known, so none of its geometries is a source"
            ),
            SourceProblem::IrcEndIsTs { end, max_delta } => format!(
                "the IRC {} end is the TS: the trajectory's last frame differs from the TS by at most {max_delta} Å in \
                 every interatomic distance (within 1e-3 Å), so it is not an endpoint",
                end.letter()
            ),
        }
    }
}

/// A REFUSED reason, one variant per row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RefusedReason {
    /// R1: lines outside the closed grammar; the first is quoted, `more` counts the rest.
    OutsideGrammar { line: usize, excerpt: String, why: String, more: usize },
    /// R2: coordinates in the text (a `*` line, a `%coords` block or a `%docker GRIDCENTER` position).
    Coordinates { line: usize, excerpt: String },
    /// R3: compute shape set by the model (`%pal`, `%maxcore`, `! PALn`).
    ComputeShape { what: String },
    /// R4: the source cannot be chained from.
    Source(SourceProblem),
    /// R5: an element the parity check cannot count.
    UnknownElement { symbol: String },
    /// R5: charge and multiplicity that no electron count allows.
    ParityImpossible { electrons: i64, multiplicity: i64 },
    /// R5: a charge or multiplicity so large that the electron count overflows (checked
    /// arithmetic; a wrapped count could pass the parity test by accident).
    ChargeMultOutOfRange { charge: i64, multiplicity: i64 },
    /// R6: an atom index of `list` (`constraint`, or a `%docker` `GRIDCENTERATOMS` or `BIAS` list)
    /// that is not an integer in `[0, atom_count)`; `bad` holds the tokens as written (an unreadable
    /// one included, never dropped).
    AtomIndex { list: &'static str, entry: String, bad: Vec<String>, atom_count: usize },
    /// R6: an atom list whose form is not one a run recorded (`07`, `a:a`, a duplicate, a `BIAS` with
    /// an unrun shape); `why` names the form.
    AtomListForm { list: &'static str, entry: String, why: String },
    /// R7: a `%geom Scan` without an Opt-family token.
    ScanWithoutOpt,
    /// R8: too many open proposals.
    TooManyProposals { open: u32 },
    /// R9: a NEB-family token.
    Neb { token: String },
    /// Not a row: the assembly post-condition failed (rule #9), an internal error.
    Internal { detail: String },
}

impl RefusedReason {
    /// The ADR row, e.g. `"R1"`.
    pub fn row(&self) -> &'static str {
        match self {
            RefusedReason::OutsideGrammar { .. } => "R1",
            RefusedReason::Coordinates { .. } => "R2",
            RefusedReason::ComputeShape { .. } => "R3",
            RefusedReason::Source(_) => "R4",
            RefusedReason::UnknownElement { .. }
            | RefusedReason::ParityImpossible { .. }
            | RefusedReason::ChargeMultOutOfRange { .. } => "R5",
            RefusedReason::AtomIndex { .. } | RefusedReason::AtomListForm { .. } => "R6",
            RefusedReason::ScanWithoutOpt => "R7",
            RefusedReason::TooManyProposals { .. } => "R8",
            RefusedReason::Neb { .. } => "R9",
            RefusedReason::Internal { .. } => "internal",
        }
    }

    /// The reason for a human (and the model).
    pub fn message(&self) -> String {
        match self {
            RefusedReason::OutsideGrammar { line, excerpt, why, more } => {
                let others = if *more > 0 { format!(" (and {more} more)") } else { String::new() };
                format!("line {line} is outside the header grammar: {why}: `{excerpt}`{others}")
            }
            RefusedReason::Coordinates { line, excerpt } => format!(
                "line {line} carries coordinates (`{excerpt}`); geometry comes only from the source reference"
            ),
            RefusedReason::ComputeShape { what } => {
                format!("{what} sets the compute shape, which belongs to the app")
            }
            RefusedReason::Source(p) => p.message(),
            RefusedReason::UnknownElement { symbol } => format!("unknown element `{symbol}` in the source"),
            RefusedReason::ParityImpossible { electrons, multiplicity } => format!(
                "multiplicity {multiplicity} is impossible for {electrons} electrons"
            ),
            RefusedReason::ChargeMultOutOfRange { charge, multiplicity } => format!(
                "charge {charge} and multiplicity {multiplicity} are outside any electron count"
            ),
            RefusedReason::AtomIndex { list, entry, bad, atom_count } => format!(
                "{list} `{entry}` names atom index {}, not an integer in 0..{atom_count} (0-based)",
                bad.join(", ")
            ),
            RefusedReason::AtomListForm { list, entry, why } => {
                format!("{list} `{entry}` is not a form recorded by a run: {why}")
            }
            RefusedReason::ScanWithoutOpt => {
                "a %geom Scan needs an Opt-family keyword; without one ORCA runs a single point".into()
            }
            RefusedReason::TooManyProposals { open } => {
                format!("{open} proposals are already waiting for Anton (the cap is {MAX_OPEN_PROPOSALS})")
            }
            RefusedReason::Neb { token } => format!(
                "`{token}` needs two endpoints and this tool takes one geometry source; Anton runs a NEB from the app"
            ),
            RefusedReason::Internal { detail } => format!("internal error: {detail}"),
        }
    }
}

/// Why the grant does not cover the job (P5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum GrantProblem {
    NoGrant,
    /// The header names no method token (e.g. `! Opt Freq`): no level to match, whatever the grant.
    NoMethodLevel,
    Expired,
    Revoked,
    TargetNotGranted,
    LevelNotGranted { signature: String },
    MaxJobsUsed { charged: u32, max: u32 },
    MaxInFlightReached { in_flight: u32, max: u32 },
}

/// A PROPOSED reason, one variant per row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ProposedReason {
    /// P1: a new species; Anton confirms its charge and multiplicity by running the draft.
    NewSpecies { kind: SourceKind, charge: i64, multiplicity: i64 },
    /// P2: outside the block-key allowlist.
    NotAllowlisted(P2Finding),
    /// P3: a frequency job whose source is not a converged optimization at the same signature.
    FreqWithoutConvergedOpt,
    /// P4: the memory preflight warns, or the target's memory is unknown.
    Memory(MemoryVerdict),
    /// P5: the grant does not cover the job.
    Grant(GrantProblem),
}

impl ProposedReason {
    /// The ADR row, e.g. `"P1"`.
    pub fn row(&self) -> &'static str {
        match self {
            ProposedReason::NewSpecies { .. } => "P1",
            ProposedReason::NotAllowlisted(_) => "P2",
            ProposedReason::FreqWithoutConvergedOpt => "P3",
            ProposedReason::Memory(_) => "P4",
            ProposedReason::Grant(_) => "P5",
        }
    }

    /// The reason for a human (and the model).
    pub fn message(&self) -> String {
        match self {
            ProposedReason::NewSpecies { kind, charge, multiplicity } => {
                let from = match kind {
                    SourceKind::Smiles => "the SMILES sidecar, which always gives multiplicity 1",
                    _ => "the molecule's stored columns",
                };
                format!("a new species: charge {charge}, multiplicity {multiplicity} (from {from}); Anton confirms by running it")
            }
            ProposedReason::NotAllowlisted(f) => format!("{}: {}", f.block, f.detail),
            ProposedReason::FreqWithoutConvergedOpt => {
                "a frequency job needs a converged optimization at the same method signature as its source".into()
            }
            // Read for either target (M1a Open item): a server's facts come from its connection
            // test, this machine's from /proc/meminfo and the data directory, read now.
            ProposedReason::Memory(MemoryVerdict::Unknown) => "the target's memory or free disk is unknown \
                (a server: re-run the connection test; this machine: /proc/meminfo or the data directory \
                could not be read)"
                .into(),
            ProposedReason::Memory(_) => "the memory preflight warns for this target (RAM or free disk)".into(),
            ProposedReason::Grant(g) => match g {
                GrantProblem::NoGrant => "there is no grant".into(),
                GrantProblem::NoMethodLevel => "no method level stated".into(),
                GrantProblem::Expired => "the grant has expired".into(),
                GrantProblem::Revoked => "the grant was revoked".into(),
                GrantProblem::TargetNotGranted => "the target is not in the grant".into(),
                GrantProblem::LevelNotGranted { signature } => {
                    format!("the method signature `{signature}` is not one of the grant's levels")
                }
                GrantProblem::MaxJobsUsed { charged, max } => format!("the grant's jobs are used up ({charged} of {max})"),
                GrantProblem::MaxInFlightReached { in_flight, max } => {
                    format!("{in_flight} granted jobs are in flight (the cap is {max})")
                }
            },
        }
    }
}

/// The outcome of `create_job`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Disposition {
    Refused(Vec<RefusedReason>),
    Proposed(Vec<ProposedReason>),
    Submitted,
}

/// An element symbol with its case normalised (C6): first letter upper, the rest lower.
pub(crate) fn normalise_element(symbol: &str) -> String {
    let mut cs = symbol.chars();
    match cs.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + &cs.as_str().to_ascii_lowercase(),
        None => String::new(),
    }
}

/// True for a `%docker` word that is, or begins as, the `GRIDCENTER` keyword (F-b): its leading
/// `[A-Za-z0-9_]` run, ASCII case-folded, is `gridcenter`. Our lexer splits words on space, tab and
/// `#` only, and the manual allows an optional `=` and an array index, so `GRIDCENTER=1,2,3`,
/// `GridCenter[0] 1.0` and `GRIDCENTER,1,2,3` are one word each. `GRIDCENTERATOMS` has the run
/// `gridcenteratoms` and is not matched.
pub(crate) fn is_gridcenter_word(text: &str) -> bool {
    let run: String = text.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    run.eq_ignore_ascii_case("gridcenter")
}

/// R1 and R2 from the parser's violations, plus R2/R3 from block names, R2 from a `%docker
/// GRIDCENTER` position and R3/R9 from keywords.
fn header_rows(header: &ParsedHeader, out: &mut Vec<RefusedReason>) {
    let mut outside: Vec<(usize, &str, &str)> = Vec::new();
    for v in &header.violations {
        match v {
            Violation::OutsideGrammar { line, excerpt, why } => outside.push((*line, excerpt, why)),
            Violation::Coordinates { line, excerpt } => {
                out.push(RefusedReason::Coordinates { line: *line, excerpt: excerpt.clone() });
            }
        }
    }
    if let Some((line, excerpt, why)) = outside.first() {
        out.push(RefusedReason::OutsideGrammar {
            line: *line,
            excerpt: excerpt.to_string(),
            why: why.to_string(),
            more: outside.len() - 1,
        });
    }
    for (line, name) in header.all_block_names() {
        match name {
            "coords" => out.push(RefusedReason::Coordinates { line, excerpt: "%coords".into() }),
            "pal" | "maxcore" => out.push(RefusedReason::ComputeShape { what: format!("%{name}") }),
            _ => {}
        }
    }
    // `GRIDCENTER x, y, z` is a Cartesian position the model would write (ADR-027 W3-D, F-b);
    // `GRIDCENTERATOMS` names the same place by reference.
    for block in header.blocks.iter().filter(|b| b.name == "docker") {
        for item in &block.items {
            if let BlockItem::Token(t) = item {
                if t.kind == TokenKind::Word && is_gridcenter_word(&t.text) {
                    out.push(RefusedReason::Coordinates { line: t.line, excerpt: "%docker GRIDCENTER".into() });
                }
            }
        }
    }
    for k in header.keywords() {
        if is_pal_token(k) {
            out.push(RefusedReason::ComputeShape { what: format!("`! {k}`") });
        }
        if NEB_FAMILY.iter().any(|n| k.eq_ignore_ascii_case(n)) {
            out.push(RefusedReason::Neb { token: k.to_string() });
        }
    }
}

/// R4, R5 and R6 from the source.
fn source_rows(header: &ParsedHeader, source: &Result<ResolvedSource, ResolveError>, out: &mut Vec<RefusedReason>) {
    let src = match source {
        Ok(s) => s,
        Err(e) => {
            out.push(RefusedReason::Source(e.problem()));
            return;
        }
    };
    if src.terminal_success == Some(false) {
        out.push(RefusedReason::Source(SourceProblem::NotTerminalSuccess));
    } else if src.kind.is_job_derived() && src.terminal_success.is_none() {
        out.push(RefusedReason::Source(SourceProblem::TerminalStateUnknown));
    }
    if src.converged == Some(false) {
        out.push(RefusedReason::Source(SourceProblem::NotConverged));
    }
    // An IRC end (ADR-029 §2): a converged end is a source for any job; an end ORCA stopped at
    // MaxIter, or left without a banner, only for an Opt-family job, which finishes the descent.
    if let Some(e) = src.irc_end {
        match e.verdict {
            IrcEndVerdict::Converged => {}
            IrcEndVerdict::Absent => {
                out.push(RefusedReason::Source(SourceProblem::IrcEndAbsent { end: e.end, why: IrcAbsence::NotRun }));
            }
            IrcEndVerdict::MaxIterations | IrcEndVerdict::Unknown => {
                if !has_keyword(header, &OPT_FAMILY) {
                    out.push(RefusedReason::Source(SourceProblem::IrcEndNotConverged { end: e.end, verdict: e.verdict }));
                }
            }
        }
    }
    if src.atoms.is_empty() {
        out.push(RefusedReason::Source(SourceProblem::NoAtoms));
    }

    // R5 (C6): electrons = Σ Z − charge; impossible if the parity is wrong, the multiplicity is
    // below 1, or there are more unpaired electrons than electrons.
    // Checked arithmetic throughout: a wrapped count could pass the parity test by accident, and an
    // overflow is itself R5 (the M1a verifier's LOW finding).
    let mut z_sum: Option<i64> = Some(0);
    let mut elements_known = true;
    for a in &src.atoms {
        match z_of(&normalise_element(&a.element)) {
            Some(z) => z_sum = z_sum.and_then(|s| s.checked_add(i64::from(z))),
            None => {
                elements_known = false;
                out.push(RefusedReason::UnknownElement { symbol: a.element.clone() });
            }
        }
    }
    match &src.charge_mult {
        Err(e) => out.push(RefusedReason::Source(SourceProblem::ChargeMultUnreadable(e.clone()))),
        Ok(cm) if elements_known && !src.atoms.is_empty() => {
            let m = cm.multiplicity;
            let electrons = z_sum.and_then(|s| s.checked_sub(cm.charge));
            // m ≥ 1 is checked first, so `m - 1` cannot overflow.
            let unpaired = if m < 1 { None } else { Some(m - 1) };
            match (electrons, unpaired) {
                (None, _) => out.push(RefusedReason::ChargeMultOutOfRange { charge: cm.charge, multiplicity: m }),
                (Some(electrons), None) => out.push(RefusedReason::ParityImpossible { electrons, multiplicity: m }),
                (Some(electrons), Some(unpaired)) => match electrons.checked_add(unpaired) {
                    None => out.push(RefusedReason::ChargeMultOutOfRange { charge: cm.charge, multiplicity: m }),
                    Some(sum) if electrons < 0 || sum % 2 != 0 || unpaired > electrons => {
                        out.push(RefusedReason::ParityImpossible { electrons, multiplicity: m });
                    }
                    Some(_) => {}
                },
            }
        }
        Ok(_) => {}
    }

    // R6 (C10): every constraint entry's indices, whatever its type, against the source's count.
    let n = src.atoms.len();
    for entry in constraint_entries(header) {
        let bad: Vec<String> = entry
            .index_tokens
            .into_iter()
            .filter(|t| parse_index(t).is_none_or(|i| i as usize >= n))
            .collect();
        if !bad.is_empty() {
            out.push(RefusedReason::AtomIndex { list: "constraint", entry: entry.text, bad, atom_count: n });
        }
    }
    // R6 (ADR-027 W3-D): the `%docker` atom lists, against the same count. n is the source's atom
    // count in both modes: the main `* xyz` is the host in plain DOCKER and the solute in SOLVATOR.
    for entry in docker_list_entries(header) {
        docker_list_rows(&entry, n, out);
    }
}

/// What is wrong with one `%docker` list: `bad` are tokens that are not an integer in `[0, n)`
/// (unreadable or out of range); `forms` are the ways a readable one is not a form a run recorded.
#[derive(Debug, Default, PartialEq, Eq)]
struct ListFindings {
    bad: Vec<String>,
    forms: Vec<String>,
}

/// The R6 reasons of one `%docker` list entry, if any.
fn docker_list_rows(entry: &DockerListEntry, n: usize, out: &mut Vec<RefusedReason>) {
    let (list, found) = match entry.list {
        DockerList::GridCenterAtoms => ("%docker GRIDCENTERATOMS list", grid_center_atoms_findings(&entry.items, n)),
        DockerList::Bias => ("%docker BIAS list", bias_findings(&entry.items, n)),
    };
    if !found.bad.is_empty() {
        out.push(RefusedReason::AtomIndex { list, entry: entry.text.clone(), bad: found.bad, atom_count: n });
    }
    if !found.forms.is_empty() {
        out.push(RefusedReason::AtomListForm { list, entry: entry.text.clone(), why: found.forms.join("; ") });
    }
}

/// `GRIDCENTERATOMS`: every token is an index or a range `a:b` (`a < b`), each end an index
/// [`parse_index`] reads in a recorded form, all in `[0, n)`, and no index twice after the ranges are
/// expanded. Measured: an index equal to n segfaults ORCA (`wiki/orca/docker.md`). Anything else — a
/// comma, a sign, a letter, a third `:` — is `bad`; ranges are expanded only once their ends are
/// in range, so a huge `0:4294967295` is never walked.
fn grid_center_atoms_findings(items: &[String], n: usize) -> ListFindings {
    let mut f = ListFindings::default();
    if items.is_empty() {
        f.forms.push("an empty list".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for token in items {
        let ends: Vec<&str> = token.split(':').collect();
        let parsed: Option<Vec<u32>> = if ends.len() <= 2 { ends.iter().map(|e| parse_index(e)).collect() } else { None };
        let Some(parsed) = parsed.filter(|p| p.iter().all(|i| (*i as usize) < n)) else {
            f.bad.push(token.clone());
            continue;
        };
        if let Some(e) = ends.iter().find(|e| !is_recorded_index_form(e)) {
            f.forms.push(format!("`{e}` is not an index form recorded by a run"));
            continue;
        }
        let covered = match parsed.as_slice() {
            [a, b] if a >= b => {
                f.forms.push(format!("the range `{token}` needs a < b (`a:a` and `a > b` were not run)"));
                continue;
            }
            [a, b] => *a..=*b,
            [a] => *a..=*a,
            _ => continue, // unreachable: `ends` has one or two parts
        };
        for i in covered {
            if !seen.insert(i) {
                f.forms.push(format!("index {i} appears twice (a duplicate, after range expansion, was not run)"));
            }
        }
    }
    f
}

/// True for `\d+(\.\d+)?` over ASCII digits: the form of every `Rmin` and `E` a run used (no sign,
/// no exponent).
fn is_plain_decimal(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match text.split_once('.') {
        Some((whole, frac)) => digits(whole) && digits(frac),
        None => digits(text),
    }
}

/// `BIAS`: exactly `{ B i j }` or `{ B i j Rmin E }` (the forms run: 0 or 2 trailing values), with an
/// upper-case `B`, `i` an index form, `j` an index form in `[0, n)` (ORCA does not refuse a `j` in
/// `[n, n + n_guest)`: plain DOCKER accepts it, SOLVATOR places no solvent, exit 0), and `Rmin` and
/// `E` plain decimals. `i` is not range-checked: the guest's atom count is not known before the run,
/// and an `i` past it is a clean ORCA error (exit 25). The manual's third value `alpha` was never run,
/// so a list holding one is refused.
fn bias_findings(items: &[String], n: usize) -> ListFindings {
    const FORMS: &str = "`{ B i j }` or `{ B i j Rmin E }`";
    let mut f = ListFindings::default();
    let (i, j, values) = match items {
        [_, i, j] => (i, j, &items[3..]),
        [_, i, j, _, _] => (i, j, &items[3..]),
        _ => {
            f.forms.push(format!("a `BIAS` list is {FORMS}, not {} token(s)", items.len()));
            return f;
        }
    };
    if items[0] != "B" {
        f.forms.push(format!("the first token is `{}`, not an upper-case `B`", items[0]));
    }
    if parse_index(i).is_none() || !is_recorded_index_form(i) {
        f.forms.push(format!("`i` (`{i}`) is not an index form recorded by a run"));
    }
    match parse_index(j) {
        Some(x) if (x as usize) < n => {
            if !is_recorded_index_form(j) {
                f.forms.push(format!("`j` (`{j}`) is not an index form recorded by a run"));
            }
        }
        _ => f.bad.push(j.clone()),
    }
    for v in values.iter().filter(|v| !is_plain_decimal(v)) {
        f.forms.push(format!("`{v}` is not a plain decimal (no sign, no exponent) as `Rmin` and `E` were run"));
    }
    f
}

/// True when the header has a `%geom` block with a `Scan` sub-block.
fn has_scan(header: &ParsedHeader) -> bool {
    header.blocks.iter().filter(|b| b.name == "geom").any(|b| {
        b.items.iter().any(|i| matches!(i, BlockItem::SubBlock(s) if s.name == "scan"))
    })
}

/// P5: every way the grant fails to cover the job.
fn grant_rows(grant: Option<&GrantSnapshot>, target: &Target, sig: &MethodSignature, out: &mut Vec<ProposedReason>) {
    // An empty signature never matches a level, even an empty one a grant might hold.
    if sig.keywords.is_empty() {
        out.push(ProposedReason::Grant(GrantProblem::NoMethodLevel));
    }
    let Some(g) = grant else {
        out.push(ProposedReason::Grant(GrantProblem::NoGrant));
        return;
    };
    match g.status {
        GrantStatus::Active => {}
        GrantStatus::Expired => out.push(ProposedReason::Grant(GrantProblem::Expired)),
        GrantStatus::Revoked => out.push(ProposedReason::Grant(GrantProblem::Revoked)),
    }
    if !g.targets.contains(target) {
        out.push(ProposedReason::Grant(GrantProblem::TargetNotGranted));
    }
    if !g.levels.contains(sig) {
        out.push(ProposedReason::Grant(GrantProblem::LevelNotGranted { signature: sig.display() }));
    }
    if g.charged_jobs >= g.max_jobs {
        out.push(ProposedReason::Grant(GrantProblem::MaxJobsUsed { charged: g.charged_jobs, max: g.max_jobs }));
    }
    if g.in_flight >= g.max_in_flight {
        out.push(ProposedReason::Grant(GrantProblem::MaxInFlightReached { in_flight: g.in_flight, max: g.max_in_flight }));
    }
}

/// P5 alone: every way `grant` fails to cover a job for `target` at `sig`. M1b's test-only step A
/// (`steps::charge_and_insert_conn`) re-runs exactly these rows on the grant it re-reads inside its
/// `BEGIN IMMEDIATE` transaction; `create_job`'s step A (`steps::decide_conn`) runs the whole
/// classifier there, so the classifier and step A can never disagree on what covers. Test-only, with
/// its one caller.
#[cfg(test)]
pub(crate) fn grant_problems(grant: Option<&GrantSnapshot>, target: &Target, sig: &MethodSignature) -> Vec<ProposedReason> {
    let mut out = Vec::new();
    grant_rows(grant, target, sig, &mut out);
    out
}

/// Classify one `create_job` call (ADR-027 decision 3).
pub fn classify_mcp_job(input: &ClassifyInput) -> Disposition {
    let header = input.header;
    let has_opt = has_keyword(header, &OPT_FAMILY);

    // --- REFUSED: R1–R9 ---
    let mut refused = Vec::new();
    header_rows(header, &mut refused); // R1, R2, R3, R9
    source_rows(header, input.source, &mut refused); // R4, R5, R6
    if has_scan(header) && !has_opt {
        refused.push(RefusedReason::ScanWithoutOpt); // R7
    }
    if input.open_proposals >= MAX_OPEN_PROPOSALS {
        refused.push(RefusedReason::TooManyProposals { open: input.open_proposals }); // R8
    }
    if !refused.is_empty() {
        return Disposition::Refused(refused);
    }
    // R4 passed, so the source resolved; this `Err` arm is unreachable but fails closed.
    let src = match input.source {
        Ok(s) => s,
        Err(e) => return Disposition::Refused(vec![RefusedReason::Source(e.problem())]),
    };

    // --- PROPOSED: P1–P5 ---
    let mut proposed = Vec::new();
    if matches!(src.kind, SourceKind::Molecule | SourceKind::Smiles) {
        // R4 passed, so charge_mult is Ok.
        if let Ok(cm) = &src.charge_mult {
            proposed.push(ProposedReason::NewSpecies { kind: src.kind, charge: cm.charge, multiplicity: cm.multiplicity });
        }
    }
    proposed.extend(allowlist_findings(header).into_iter().map(ProposedReason::NotAllowlisted));
    let sig = method_signature(header);
    let freq_type = has_keyword(header, &FREQ_TYPE) && !has_opt;
    let converged_opt_at_same_level =
        src.kind.takes_job_verdict() && src.converged == Some(true) && src.opt_signature.as_ref() == Some(&sig);
    if freq_type && !converged_opt_at_same_level {
        proposed.push(ProposedReason::FreqWithoutConvergedOpt);
    }
    if input.memory != MemoryVerdict::Fits {
        proposed.push(ProposedReason::Memory(input.memory));
    }
    grant_rows(input.grant, input.target, &sig, &mut proposed);
    if !proposed.is_empty() {
        return Disposition::Proposed(proposed);
    }
    Disposition::Submitted
}
