//! Incremental convergence parser for the live dashboard.
//!
//! Fed the **same** stdout stream `local_backend::drive_job` already tails, one
//! line at a time — the output file is never re-read while a job runs (domain
//! rule #5). Two things are extracted for the learning-instrument dashboard:
//!
//!   * **SCF iterations** — energy + ΔE per iteration, for the SCF progress line
//!     and (indirectly) how many cycles a step took.
//!   * **Geometry optimization steps** — per-cycle energy + the convergence
//!     criteria (gradient/step vs their tolerances) that drive the plots.
//!
//! ORCA's SCF table shape differs between algorithms (DIIS / SOSCF / TRAH) and
//! between versions, so the row parse is **tolerant**: a line is an SCF
//! iteration iff it starts with an integer, its second token is a negative
//! decimal (the energy), and it has ≥3 numeric fields. Anything else is silently
//! skipped. Crucially, SCF-row parsing only runs **inside** an SCF table (gated
//! by the `Iteration ... Energy (Eh)` column header): Freq output prints
//! normal-mode eigenvector rows that match the row shape exactly but are not SCF
//! data — the gate is what keeps them out.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde::Serialize;

use crate::parse::irc::path_summary::{BlockCheck, PathBlock, PathSummaryScan};
use crate::parse::irc::{IrcBannerScan, IrcSummary};
use crate::result_extraction::extract_final_energy;

/// One SCF iteration.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ScfPoint {
    /// Optimization cycle this SCF belongs to; `0` for a single point.
    pub cycle: u32,
    pub iter: u32,
    pub energy: f64,
    pub delta_e: f64,
}

/// One geometry-convergence criterion (a row of the `|Geometry convergence|`
/// table): its current value, ORCA's tolerance for it, and whether it's met.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Criterion {
    pub name: String,
    pub value: f64,
    pub tolerance: f64,
    pub converged: bool,
}

/// One geometry optimization step: its cycle, the cycle's final energy (if seen
/// yet), and the convergence criteria emitted at the end of the cycle.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct OptPoint {
    pub cycle: u32,
    pub energy: Option<f64>,
    pub criteria: Vec<Criterion>,
}

/// A datapoint completed by a fed line. Internally tagged so the frontend can
/// discriminate on `kind` (`scf` / `opt`) with the payload flattened alongside.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ConvergenceEvent {
    Scf(ScfPoint),
    Opt(OptPoint),
}

/// Incremental line-by-line parser. One instance per running job.
#[derive(Default)]
pub struct ConvergenceParser {
    /// Current geometry optimization cycle (0 until the first cycle marker →
    /// single points stay at 0).
    current_cycle: u32,
    /// Inside an SCF iteration table (between the column header and the table's
    /// end). Gates the tolerant row parse so Freq eigenvector rows are ignored.
    in_scf: bool,
    /// Last `FINAL SINGLE POINT ENERGY` seen since the current cycle began — the
    /// energy attached to this cycle's `OptPoint`.
    pending_energy: Option<f64>,
    /// Inside a `|Geometry convergence|` block, accumulating its criteria.
    in_geom_conv: bool,
    criteria: Vec<Criterion>,
}

impl ConvergenceParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one line; return any datapoint it completes.
    pub fn feed(&mut self, line: &str) -> Option<ConvergenceEvent> {
        // A new optimization cycle: bump the counter, reset per-cycle state.
        if line.contains("GEOMETRY OPTIMIZATION CYCLE") {
            if let Some(n) = parse_cycle_number(line) {
                self.current_cycle = n;
            }
            self.pending_energy = None;
            self.in_scf = false;
            self.in_geom_conv = false;
            self.criteria.clear();
            return None;
        }

        // Per-cycle final energy (reuse the result-extraction regex, domain rule
        // #5-friendly — one line at a time).
        if line.contains("FINAL SINGLE POINT ENERGY") {
            if let Some(e) = extract_final_energy(line) {
                self.pending_energy = Some(e);
            }
            return None;
        }

        // Geometry convergence block: start collecting criteria.
        if line.contains("|Geometry convergence|") {
            self.in_geom_conv = true;
            self.criteria.clear();
            return None;
        }

        if self.in_geom_conv {
            // A dashed rule *after* ≥1 criterion closes the block and emits.
            if !self.criteria.is_empty() && is_rule_line(line) {
                self.in_geom_conv = false;
                let point = OptPoint {
                    cycle: self.current_cycle,
                    energy: self.pending_energy,
                    criteria: std::mem::take(&mut self.criteria),
                };
                return Some(ConvergenceEvent::Opt(point));
            }
            if let Some(c) = parse_criterion(line) {
                self.criteria.push(c);
            }
            // Header / leading rule / blank lines fall through as no-ops.
            return None;
        }

        // Entering an SCF iteration table. ORCA 6 prints an `Iteration ...
        // Energy (Eh)` column header per DIIS/SOSCF sub-table; older builds
        // print `SCF ITERATIONS`. Either opens the gate.
        if is_scf_header(line) {
            self.in_scf = true;
            return None;
        }

        if self.in_scf {
            // The table's end (convergence banner or the TOTAL SCF ENERGY
            // section) closes the gate.
            if is_scf_end(line) {
                self.in_scf = false;
                return None;
            }
            if let Some(p) = parse_scf_iteration(line, self.current_cycle) {
                return Some(ConvergenceEvent::Scf(p));
            }
        }

        None
    }
}

/// The integer after `CYCLE` in a `GEOMETRY OPTIMIZATION CYCLE N` marker.
fn parse_cycle_number(line: &str) -> Option<u32> {
    let mut toks = line.split_whitespace();
    while let Some(t) = toks.next() {
        if t == "CYCLE" {
            return toks.next()?.parse().ok();
        }
    }
    None
}

/// The `Iteration ... Energy (Eh)` column header (any SCF algorithm), or the
/// legacy `SCF ITERATIONS` banner.
fn is_scf_header(line: &str) -> bool {
    (line.contains("Iteration") && line.contains("Energy (Eh)")) || line.contains("SCF ITERATIONS")
}

/// A line that marks the end of the SCF iteration table.
fn is_scf_end(line: &str) -> bool {
    line.contains("SCF CONVERGED")
        || line.contains("SCF NOT CONVERGED")
        || line.contains("TOTAL SCF ENERGY")
}

/// A pure dashed rule line (`------...`), used to bound the convergence block.
fn is_rule_line(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3 && t.chars().all(|c| c == '-')
}

/// Tolerantly parse an SCF iteration row: `<int iter> <-energy> <ΔE> ...` with
/// ≥3 numeric fields. Returns `None` for anything that doesn't fit (skipped).
fn parse_scf_iteration(line: &str, cycle: u32) -> Option<ScfPoint> {
    let toks: Vec<&str> = line.split_whitespace().collect();
    if toks.len() < 3 {
        return None;
    }
    // First token: a pure integer iteration number (no dot → rejects `1.` etc.).
    let iter: u32 = toks[0].parse().ok()?;
    // Second token: the energy — a negative decimal.
    if !(toks[1].starts_with('-') && toks[1].contains('.')) {
        return None;
    }
    let energy: f64 = toks[1].parse().ok()?;
    if energy >= 0.0 {
        return None;
    }
    // Third token: ΔE (may be positive, negative, or scientific).
    let delta_e: f64 = toks[2].parse().ok()?;
    Some(ScfPoint {
        cycle,
        iter,
        energy,
        delta_e,
    })
}

/// Parse one `|Geometry convergence|` criterion row: a (possibly two-word) name,
/// then value, tolerance, and a trailing `YES`/`NO`. Returns `None` for the
/// header, rule, and summary (`Max(Bonds) ...`) lines.
fn parse_criterion(line: &str) -> Option<Criterion> {
    let toks: Vec<&str> = line.split_whitespace().collect();
    if toks.len() < 4 {
        return None;
    }
    // Converged flag is the last token.
    let converged = match toks.last()?.to_ascii_uppercase().as_str() {
        "YES" => true,
        "NO" => false,
        _ => return None,
    };
    // The name is everything up to the first numeric token (the value).
    let value_idx = toks.iter().position(|t| t.parse::<f64>().is_ok())?;
    if value_idx == 0 {
        return None; // no name
    }
    let name = toks[..value_idx].join(" ");
    let value: f64 = toks.get(value_idx)?.parse().ok()?;
    let tolerance: f64 = toks.get(value_idx + 1)?.parse().ok()?;
    Some(Criterion {
        name,
        value,
        tolerance,
        converged,
    })
}

// --------------------------------------------------------------------------- //
// Overall optimization-convergence verdict (streamed over the whole output)     //
// --------------------------------------------------------------------------- //

/// The **overall** verdict of a geometry optimization, distinct from the per-cycle
/// [`Criterion::converged`] flags. A geometry optimization either converges
/// (`*** OPTIMIZATION RUN DONE ***`) or exhausts its cycle budget (`The optimization
/// did not converge but reached the maximum ...`); a job with **no** optimization at
/// all (single point, GOAT) prints neither and is `NotApplicable`. A relaxed scan prints one
/// `*** OPTIMIZATION RUN DONE ***` per scan step (measured: 6, 15, 144 markers on real scans)
/// but never reaches this verdict — it is routed to its own profile parse first.
///
/// This is why the app can now report a max-cycles OptTS honestly: ORCA still prints
/// `ORCA TERMINATED NORMALLY` and exits 0 on a non-converged optimization (the job is
/// `Completed`), so the completion detector (rule #6) alone cannot tell a converged
/// result from an unconverged one — the verdict is a **quality flag**, read here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum OptVerdict {
    /// `*** OPTIMIZATION RUN DONE ***` present — the optimization converged.
    Converged,
    /// Reached the maximum number of cycles without converging.
    NotConverged,
    /// No optimization verdict in the output — a single point / scan / GOAT.
    NotApplicable,
}

impl OptVerdict {
    /// The stored three-state flag (`ParsedResults::converged`): converged → `Some(true)`,
    /// not-converged → `Some(false)`, not-applicable → `None`. Only `Some(false)` drives a UI
    /// state change; `Some(true)` and `None` render identically (a clean COMPLETED).
    pub fn as_flag(self) -> Option<bool> {
        match self {
            OptVerdict::Converged => Some(true),
            OptVerdict::NotConverged => Some(false),
            OptVerdict::NotApplicable => None,
        }
    }
}

/// The exact converged marker ORCA prints at the end of a converged optimization.
const CONVERGED_MARKER: &str = "*** OPTIMIZATION RUN DONE ***";
/// The exact max-cycles marker (measured — `wiki/orca/convergence-status.md`). ORCA
/// wraps the sentence, so we match only the leading, stable prefix.
const NOT_CONVERGED_MARKER: &str = "The optimization did not converge but reached the maximum";

/// The verdict one output line carries, if it is a verdict marker. Exact substrings, not
/// fuzzy (an SCF `CONVERGED` line is not a marker). The not-converged marker is checked first
/// so honesty dominates on the (never observed) line holding both.
fn line_verdict(line: &str) -> Option<OptVerdict> {
    if line.contains(NOT_CONVERGED_MARKER) {
        Some(OptVerdict::NotConverged)
    } else if line.contains(CONVERGED_MARKER) {
        Some(OptVerdict::Converged)
    } else {
        None
    }
}

/// What one streamed pass over an output found: the verdict of the **last** marker, plus
/// whether an EARLIER optimization in the same output did not converge although the last one
/// did ([`Self::earlier_not_converged`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerdictScan {
    pub verdict: OptVerdict,
    /// `true` iff a not-converged marker occurs BEFORE the last marker AND the last marker is
    /// converged — a multi-step output (`%compound`, `$new_job`) whose final optimization
    /// converged after an earlier one exhausted its cycles. The verdict stays the last marker's;
    /// this is the warning beside it. Measured: 0 of 695 local outputs hold both markers, so it
    /// is a guard, not an observed case. When the last marker is itself not-converged, the
    /// verdict already says so and this is `false`.
    pub earlier_not_converged: bool,
}

/// Everything the one streamed pass over `output.out` reads: the optimization verdict
/// ([`VerdictScan`]), the per-direction IRC verdict ([`IrcSummary`], ADR-029 §2) and the IRC PATH
/// SUMMARY block ([`PathBlock`], ADR-029 §2a). The IRC parts are filled for any output;
/// `parse_and_store` stores them only for an IRC job. No `Eq`: the block holds `f64`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputScan {
    pub verdicts: VerdictScan,
    /// The verdicts alone; the end details are added by `irc::path_summary::end_details`.
    pub irc: IrcSummary,
    /// The block, or the block-level check it failed (no block in a non-IRC output is
    /// `BlockCheck::Blocks { found: 0 }`).
    pub irc_path: Result<PathBlock, BlockCheck>,
}

/// Classify a geometry optimization's overall convergence by **streaming** an output line by
/// line: the verdict is the one carried by the **last** marker in the stream (the last
/// optimization to finish), or [`OptVerdict::NotApplicable`] when there is none (SP / GOAT).
/// The same single pass records whether any not-converged marker was seen, which gives
/// [`VerdictScan::earlier_not_converged`] (no second read), and feeds every line to the IRC
/// heading/banner scan ([`IrcBannerScan`]), which gives [`OutputScan::irc`], and to the IRC PATH
/// SUMMARY scan ([`PathSummaryScan`], fixed-size state), which gives [`OutputScan::irc_path`].
///
/// Why the whole stream and why the last marker. A large Opt+Freq prints
/// `*** OPTIMIZATION RUN DONE ***` before the whole frequency section, ~164 KB before the end
/// on a 33-atom molecule, so a bounded tail missed it and stored `converged = null` for a
/// converged job (`wiki/orca/convergence-status.md`). A relaxed scan prints one marker per
/// scan step, and the last one is what a tail used to see; taking the last marker keeps the
/// verdict identical to the old tail read whenever that tail held a marker (proved over every
/// output fixture by `whole_output_verdict_equals_the_old_tail_verdict_where_it_had_one`).
///
/// Rule #5: the output is never loaded whole — each line is read into one reused buffer
/// (lossy UTF-8, so a stray non-UTF-8 byte does not end the scan early).
pub fn output_scan_from_reader<R: BufRead>(mut reader: R) -> std::io::Result<OutputScan> {
    let mut verdict = OptVerdict::NotApplicable;
    let mut saw_not_converged = false;
    let mut irc = IrcBannerScan::default();
    let mut irc_path = PathSummaryScan::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            // Any not-converged marker precedes a converged last marker by construction.
            let earlier_not_converged = verdict == OptVerdict::Converged && saw_not_converged;
            return Ok(OutputScan {
                verdicts: VerdictScan { verdict, earlier_not_converged },
                irc: irc.finish(),
                irc_path: irc_path.finish(),
            });
        }
        let text = String::from_utf8_lossy(&line);
        if let Some(v) = line_verdict(&text) {
            saw_not_converged |= v == OptVerdict::NotConverged;
            verdict = v;
        }
        irc.feed(&text);
        irc_path.feed(&text);
    }
}

/// [`output_scan_from_reader`] over a job's `output.out`, streamed through a `BufReader` (rule #5).
/// `parse_and_store` runs it once per parse.
pub fn output_scan_of_file(path: &Path) -> std::io::Result<OutputScan> {
    output_scan_from_reader(BufReader::new(File::open(path)?))
}

/// The optimization part alone of [`output_scan_from_reader`].
#[cfg(test)]
pub fn verdict_scan_from_reader<R: BufRead>(reader: R) -> std::io::Result<VerdictScan> {
    output_scan_from_reader(reader).map(|s| s.verdicts)
}

/// [`verdict_scan_from_reader`] over a job's `output.out`, streamed through a `BufReader`.
#[cfg(test)]
pub fn verdict_scan_of_file(path: &Path) -> std::io::Result<VerdictScan> {
    verdict_scan_from_reader(BufReader::new(File::open(path)?))
}

/// The verdict alone of [`verdict_scan_from_reader`].
#[cfg(test)]
pub fn optimization_verdict_from_reader<R: BufRead>(reader: R) -> std::io::Result<OptVerdict> {
    verdict_scan_from_reader(reader).map(|s| s.verdict)
}

/// The verdict alone of [`verdict_scan_of_file`].
#[cfg(test)]
pub fn optimization_verdict_of_file(path: &Path) -> std::io::Result<OptVerdict> {
    verdict_scan_of_file(path).map(|s| s.verdict)
}

/// [`optimization_verdict_from_reader`] over text already in memory (the tests' fixtures).
#[cfg(test)]
pub fn optimization_verdict(text: &str) -> OptVerdict {
    // Reading from a byte slice cannot fail; NotApplicable is only the type-level fallback.
    optimization_verdict_from_reader(text.as_bytes()).unwrap_or(OptVerdict::NotApplicable)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXCERPT: &str = include_str!("../tests/fixtures/opt_output_excerpt.txt");

    /// Run the whole fixture through a fresh parser and collect every event.
    fn parse_all(text: &str) -> Vec<ConvergenceEvent> {
        let mut p = ConvergenceParser::new();
        text.lines().filter_map(|l| p.feed(l)).collect()
    }

    fn scf_points(events: &[ConvergenceEvent]) -> Vec<&ScfPoint> {
        events
            .iter()
            .filter_map(|e| match e {
                ConvergenceEvent::Scf(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    fn opt_points(events: &[ConvergenceEvent]) -> Vec<&OptPoint> {
        events
            .iter()
            .filter_map(|e| match e {
                ConvergenceEvent::Opt(o) => Some(o),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn parses_scf_iterations() {
        let events = parse_all(EXCERPT);
        let scf = scf_points(&events);
        // Cycle 1: 8 iterations (DIIS 1-5 + SOSCF 6-8); cycle 2: 4.
        assert_eq!(scf.len(), 12);
        assert_eq!(scf.first().unwrap().energy, -79.6871232228694026);
        assert_eq!(scf.last().unwrap().energy, -79.7949277548867855);
        // ΔE of the very first iteration is 0.00e+00.
        assert_eq!(scf.first().unwrap().delta_e, 0.0);
    }

    #[test]
    fn parses_geometry_convergence() {
        let events = parse_all(EXCERPT);
        let opt = opt_points(&events);
        // The second cycle's block carries all five criteria (an energy delta
        // exists once there's a previous cycle).
        let c2 = opt[1];
        assert_eq!(c2.criteria.len(), 5);

        let energy_change = &c2.criteria[0];
        assert_eq!(energy_change.name, "Energy change");
        assert_eq!(energy_change.value, -0.0000431163);
        assert_eq!(energy_change.tolerance, 0.0000050000);
        assert!(!energy_change.converged); // NO

        // RMS step is the one criterion that flipped to YES this cycle.
        let rms_step = c2.criteria.iter().find(|c| c.name == "RMS step").unwrap();
        assert!(rms_step.converged);
        let max_step = c2.criteria.iter().find(|c| c.name == "MAX step").unwrap();
        assert!(!max_step.converged);
    }

    #[test]
    fn does_not_hardcode_five_criteria() {
        // Cycle 1 legitimately has only four (no energy change yet).
        let events = parse_all(EXCERPT);
        let opt = opt_points(&events);
        assert_eq!(opt[0].criteria.len(), 4);
        assert!(opt[0].criteria.iter().all(|c| c.name != "Energy change"));
    }

    #[test]
    fn tracks_optimization_cycles() {
        let events = parse_all(EXCERPT);
        let scf = scf_points(&events);
        // The first eight SCF points are cycle 1, the last four cycle 2.
        assert!(scf[..8].iter().all(|s| s.cycle == 1));
        assert!(scf[8..].iter().all(|s| s.cycle == 2));

        let opt = opt_points(&events);
        assert_eq!(opt[0].cycle, 1);
        assert_eq!(opt[1].cycle, 2);
        // Each cycle's energy is its FINAL SINGLE POINT ENERGY.
        assert_eq!(opt[0].energy, Some(-79.791800280837));
        assert_eq!(opt[1].energy, Some(-79.791843397136));
    }

    #[test]
    fn ignores_garbage_lines() {
        let mut p = ConvergenceParser::new();
        let junk = [
            "",
            "   ",
            "some random prose about orbitals",
            "  NO LB      ZA    FRAG     MASS         X           Y           Z",
            "   0 C     6.0000    0    12.011    0.000000    0.000000    1.451310",
            "     1. B(C   1,C   0)                1.5360  0.003944 -0.0057    1.5303",
            "Max(Bonds)      0.0057      Max(Angles)    0.03",
            "-------------------------------------------------",
        ];
        for line in junk {
            assert_eq!(p.feed(line), None, "garbage produced an event: {line:?}");
        }
    }

    #[test]
    fn single_point_has_no_opt_points() {
        // A single point: an SCF table, no cycle markers, no convergence block.
        let sp = "\
----------------------------------------D-I-I-S--------------------------------------------
Iteration    Energy (Eh)           Delta-E    RMSDP     MaxDP     DIISErr   Damp  Time(sec)
-------------------------------------------------------------------------------------------
    1    -76.3200000000000000     0.00e+00  1.00e-01  2.00e-01  3.00e-01  0.700   0.0
    2    -76.4180000000000000    -9.80e-02  1.00e-02  2.00e-02  3.00e-02  0.000   0.0
                 **** Energy Check signals convergence ****
               *           SCF CONVERGED AFTER   2 CYCLES          *
TOTAL SCF ENERGY
FINAL SINGLE POINT ENERGY       -76.418000000000
                             ****ORCA TERMINATED NORMALLY****
";
        let events = parse_all(sp);
        // Only SCF points, all at cycle 0 (no optimization).
        assert_eq!(scf_points(&events).len(), 2);
        assert!(opt_points(&events).is_empty());
        assert!(scf_points(&events).iter().all(|s| s.cycle == 0));
    }

    /// Sanity-check against the two real full outputs on the dev machine (an
    /// Opt+Freq and a larger Opt). Ignored — the files live outside the repo.
    #[test]
    #[ignore = "reads real outputs from ~/.local/share"]
    fn real_full_outputs_parse_sanely() {
        for path in [
            "/home/laptop/.local/share/orcastudio/jobs/d7992449-10e3-47c9-9a16-8e22d60b955d/output.out",
            "/home/laptop/.local/share/orcastudio/jobs/99e805f5-1892-4ebb-9cb8-181cf7fc5fee/output.out",
        ] {
            if !std::path::Path::new(path).exists() {
                continue;
            }
            let text = std::fs::read_to_string(path).unwrap();
            let events = parse_all(&text);
            let scf = scf_points(&events);
            let opt = opt_points(&events);
            eprintln!("{path}: {} scf, {} opt", scf.len(), opt.len());
            // Opt cycles produced criteria blocks.
            assert!(!opt.is_empty(), "expected optimization steps in {path}");
            // The Freq eigenvector matrix (int, negative decimal, ≥3 numbers)
            // must NOT leak in as SCF points: real SCF energies for these runs
            // are around -80 / -402 Eh, never near 0.
            assert!(
                scf.iter().all(|s| s.energy < -1.0),
                "a near-zero 'SCF' energy leaked from the Freq eigenvector matrix in {path}"
            );
        }
    }

    // ── Overall optimization verdict (from the output tail) ──────────────────

    const CONVERGED_TAIL: &str = include_str!("../tests/fixtures/dexketoprofen_output_tail.out");
    const NOT_CONVERGED_TAIL: &str = include_str!("../tests/fixtures/optts_not_converged_tail.out");

    #[test]
    fn converged_tail_is_converged() {
        // The real dexketoprofen Opt tail carries `*** OPTIMIZATION RUN DONE ***`.
        assert_eq!(optimization_verdict(CONVERGED_TAIL), OptVerdict::Converged);
    }

    #[test]
    fn not_converged_tail_is_not_converged() {
        // The DA OptTS max-cycles tail carries the did-not-converge marker.
        assert_eq!(
            optimization_verdict(NOT_CONVERGED_TAIL),
            OptVerdict::NotConverged
        );
    }

    #[test]
    fn single_point_or_scan_tail_is_not_applicable() {
        // A single-point tail: SCF converges + TERMINATED NORMALLY, but NO optimization
        // verdict. BITE: a false NotConverged here would flag every SP job — the marker
        // must be the OPTIMIZATION verdict, not any "converge" word (SCF CONVERGED is present).
        let sp_tail = "\
               *           SCF CONVERGED AFTER   2 CYCLES          *
TOTAL SCF ENERGY
FINAL SINGLE POINT ENERGY       -76.418000000000
                             ****ORCA TERMINATED NORMALLY****
TOTAL RUN TIME: 0 days 0 hours 0 minutes 1 seconds
";
        assert_eq!(optimization_verdict(sp_tail), OptVerdict::NotApplicable);
    }

    #[test]
    fn both_markers_absent_is_not_applicable() {
        assert_eq!(
            optimization_verdict("just some prose with no ORCA markers at all\n"),
            OptVerdict::NotApplicable
        );
        assert_eq!(optimization_verdict(""), OptVerdict::NotApplicable);
    }

    // ── The whole-output verdict (W1-P A4) ───────────────────────────────────

    /// The bounded tail the verdict used to read (`VERDICT_TAIL_BYTES`, parser v6).
    const OLD_TAIL_BYTES: u64 = 64 * 1024;

    /// The v6 verdict, verbatim — kept as the ORACLE the whole-output verdict is checked
    /// against: on a tail that held a marker the two must agree.
    fn legacy_tail_verdict(output_tail: &str) -> OptVerdict {
        if output_tail.contains(NOT_CONVERGED_MARKER) {
            OptVerdict::NotConverged
        } else if output_tail.contains(CONVERGED_MARKER) {
            OptVerdict::Converged
        } else {
            OptVerdict::NotApplicable
        }
    }

    fn fixtures_root() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    /// Every regular file under `tests/fixtures`, recursively, in a stable order.
    fn all_fixture_files() -> Vec<std::path::PathBuf> {
        fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
            entries.sort();
            for p in entries {
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
        let mut out = Vec::new();
        walk(&fixtures_root(), &mut out);
        out
    }

    /// The real dexketoprofen Opt+Freq: its converged marker sits at line 1061 of a 200 KB
    /// fixture, ~164 KB before `ORCA TERMINATED NORMALLY`. The v6 64 KB tail missed it and stored
    /// `converged = null`; the whole-output stream (the production path, over the file) finds it.
    #[test]
    fn large_optfreq_converged_marker_outside_the_old_tail_is_found() {
        let path = fixtures_root().join("dexketoprofen_output_tail.out");
        assert_eq!(optimization_verdict_of_file(&path).unwrap(), OptVerdict::Converged);
        assert_eq!(optimization_verdict_of_file(&path).unwrap().as_flag(), Some(true));
        // The pre-state this fixes: the old tail read held no marker at all.
        let old_tail = crate::local_backend::read_tail(&path, OLD_TAIL_BYTES).unwrap();
        assert_eq!(legacy_tail_verdict(&old_tail), OptVerdict::NotApplicable);
    }

    /// The real DA OptTS that hit max cycles stays NotConverged over the whole file.
    #[test]
    fn not_converged_output_stays_not_converged_over_the_whole_file() {
        let path = fixtures_root().join("optts_not_converged_tail.out");
        assert_eq!(optimization_verdict_of_file(&path).unwrap().as_flag(), Some(false));
    }

    /// MAIN RISK (a false `converged: true`): wherever the old 64 KB tail held a marker, the
    /// whole-output verdict is IDENTICAL to it, on every fixture in the repo. It may differ only
    /// where the old tail held none. The run is not vacuous: at least three fixtures carry a
    /// marker in their tail, and the dexketoprofen fixture is the one known widening.
    #[test]
    fn whole_output_verdict_equals_the_old_tail_verdict_where_it_had_one() {
        let mut compared = 0;
        let mut widened = Vec::new();
        for path in all_fixture_files() {
            let old = legacy_tail_verdict(&crate::local_backend::read_tail(&path, OLD_TAIL_BYTES).unwrap());
            let new = optimization_verdict_of_file(&path).unwrap();
            if old == OptVerdict::NotApplicable {
                if new != OptVerdict::NotApplicable {
                    widened.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
            } else {
                assert_eq!(new, old, "{}: whole-output verdict differs from the old tail's", path.display());
                compared += 1;
            }
        }
        assert!(compared >= 3, "only {compared} fixtures had a marker in their tail");
        assert_eq!(widened, ["dexketoprofen_output_tail.out"], "the only widening is the known one");
    }

    /// Several optimizations in one output (a relaxed scan prints one `RUN DONE` per step; a
    /// compound job or an OptTS followed by another optimization prints more): the LAST marker
    /// decides. Negative control target: a first-marker implementation fails both orders.
    #[test]
    fn several_markers_the_last_one_decides() {
        let done = "                                *** OPTIMIZATION RUN DONE ***\n";
        let failed = "       The optimization did not converge but reached the maximum \n       number of optimization cycles.\n";
        let filler = "   some ordinary output line\n".repeat(50);
        let converged_last = format!("{failed}{filler}{done}{filler}");
        let not_converged_last = format!("{done}{filler}{failed}{filler}");
        let scan_like = format!("{done}{filler}{done}{filler}{done}");
        assert_eq!(optimization_verdict(&converged_last), OptVerdict::Converged);
        assert_eq!(optimization_verdict(&not_converged_last), OptVerdict::NotConverged);
        assert_eq!(optimization_verdict(&scan_like), OptVerdict::Converged);
    }

    /// W1-P A4 warning (Anton, 2026-12-05): a not-converged optimization BEFORE a converged last
    /// one sets `earlier_not_converged`; the verdict stays the last marker's. Negative-control
    /// target: a scan that never sets the flag fails the first assert.
    #[test]
    fn an_earlier_not_converged_marker_before_a_converged_last_one_is_flagged() {
        let done = "                                *** OPTIMIZATION RUN DONE ***\n";
        let failed = "       The optimization did not converge but reached the maximum \n       number of optimization cycles.\n";
        let filler = "   some ordinary output line\n".repeat(20);
        let compound = format!("{failed}{filler}{done}{filler}");
        let s = verdict_scan_from_reader(compound.as_bytes()).unwrap();
        assert_eq!(s, VerdictScan { verdict: OptVerdict::Converged, earlier_not_converged: true });
        // Also when a converged step precedes the failed one that precedes the last converged one.
        let three = format!("{done}{filler}{failed}{filler}{done}");
        assert!(verdict_scan_from_reader(three.as_bytes()).unwrap().earlier_not_converged);
    }

    /// The flag stays false wherever there is nothing to warn about: one converged marker, a
    /// scan's many converged markers, a not-converged LAST marker (the verdict itself says it),
    /// and no marker at all.
    #[test]
    fn earlier_not_converged_is_false_without_an_earlier_failure() {
        let done = "   *** OPTIMIZATION RUN DONE ***\n";
        let failed = "   The optimization did not converge but reached the maximum\n";
        for (text, verdict) in [
            (done.to_string(), OptVerdict::Converged),
            (format!("{done}{done}{done}"), OptVerdict::Converged),
            (format!("{done}{failed}"), OptVerdict::NotConverged),
            (format!("{failed}{failed}"), OptVerdict::NotConverged),
            ("no markers here\n".to_string(), OptVerdict::NotApplicable),
        ] {
            let s = verdict_scan_from_reader(text.as_bytes()).unwrap();
            assert_eq!(s, VerdictScan { verdict, earlier_not_converged: false }, "{text:?}");
        }
        // The real files: the converged dexketoprofen Opt+Freq and the not-converged OptTS.
        let root = fixtures_root();
        let dex = verdict_scan_of_file(&root.join("dexketoprofen_output_tail.out")).unwrap();
        assert_eq!(dex, VerdictScan { verdict: OptVerdict::Converged, earlier_not_converged: false });
        let ts = verdict_scan_of_file(&root.join("optts_not_converged_tail.out")).unwrap();
        assert_eq!(ts, VerdictScan { verdict: OptVerdict::NotConverged, earlier_not_converged: false });
    }

    /// A non-UTF-8 byte (ORCA prints Latin-1 in some banners) does not end the scan early: the
    /// marker after it is still seen.
    #[test]
    fn a_non_utf8_line_does_not_stop_the_stream() {
        let mut bytes = b"header\n\xff\xfe broken line\n".to_vec();
        bytes.extend_from_slice(b"   *** OPTIMIZATION RUN DONE ***\n");
        assert_eq!(optimization_verdict_from_reader(bytes.as_slice()).unwrap(), OptVerdict::Converged);
    }

    #[test]
    fn freq_eigenvector_rows_are_not_scf() {
        // Normal-mode eigenvector rows match the SCF row *shape* (int, negative
        // decimal, ≥3 numbers) but appear outside any SCF table → must be
        // ignored. This is the gate's whole reason for existing.
        let mut p = ConvergenceParser::new();
        let rows = [
            "       0      -0.000014   0.048084   0.000002   0.000000   0.145824  -0.000007",
            "       3      -0.000014   0.048084   0.000001   0.000000  -0.145824   0.000007",
        ];
        for line in rows {
            assert_eq!(p.feed(line), None);
        }
    }
}
