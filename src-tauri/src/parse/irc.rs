//! IRC endpoints (ADR-029 Part I §2, decision E5): the per-direction convergence verdict ORCA prints
//! in `output.out`, and the endpoint geometry of each direction, read from its trajectory file.
//! Measured: `wiki/orca/irc.md` (the xTB probes `p1*` and the two research DFT runs).
//!
//! # The verdict ([`IrcBannerScan`])
//! Each direction's iterations sit under a boxed heading, `*  FORWARD IRC  *` or
//! `*  BACKWARD IRC  *`, and end with one of two banners: `THE IRC HAS CONVERGED` or
//! `MAXIMUM NUMBER OF ITERATIONS REACHED - STOPPING IRC RUN`. ORCA exits 0 and prints
//! `ORCA TERMINATED NORMALLY` either way, so the banner is the only text that tells a converged end
//! from a stopped one (domain rule #6 cannot). A banner belongs to the heading right before it:
//! - a heading followed by its banner → [`IrcEndVerdict::Converged`] or
//!   [`IrcEndVerdict::MaxIterations`];
//! - a heading with neither banner after it → [`IrcEndVerdict::Unknown`];
//! - a direction whose heading never appears → [`IrcEndVerdict::Absent`] (measured: a
//!   `Direction forward` run, `a7ae475b`, prints the FORWARD heading and banner only).
//!
//! The scan is fed line by line from the one streamed pass over `output.out`
//! (`convergence::output_scan_from_reader`, rule #5); nothing here reads a file.
//!
//! # The end's detail ([`path_summary`], ADR-029 §2a)
//! The same pass reads ORCA's `IRC PATH SUMMARY` block; after its checks against the two
//! trajectories, each end gets an [`IrcEndDetail`] (frames, `E(end) − E(TS)`, gradient) beside its
//! verdict, or `None` with a `parse_warnings` entry naming the failed check.
//!
//! # The endpoint ([`read_endpoint`])
//! The **last frame** of `input_IRC_F_trj.xyz` / `input_IRC_B_trj.xyz` (E5): the one endpoint source
//! that both xTB and DFT runs write and that a remote collect brings down. The files are read whole
//! by the shared [`XyzFile`] tokenizer under its 64 MB cap; they are bounded by frames × atoms.
//! Coordinates are Å by the xyz format (measured: the last frame equals `_IRC_F.xyz` to ≤ 5e-7 Å).
//!
//! # Post-conditions (rule #9, rule #11) — against the TS, the IRC job's `final_geometry`
//! 1. every frame has the TS's atom count and element order (measured: atom order equals the TS
//!    input order in every file, including a run with the atoms permuted, `p1d`);
//! 2. **the unit witness is the FIRST frame, ratio only.** The median ratio of the first frame's
//!    interatomic distances to the TS's (pairs whose TS distance is > 0.9 Å, the `mo` reader's
//!    rule, through its own [`median_distance_ratio`]) must lie in **[0.92, 1.08]**
//!    ([`within_same_unit_band`]); outside it the end is refused ([`IrcEndError::UnitCheck`]), and
//!    ≈ 1.889 / ≈ 0.529 is the Bohr↔Å signature of a missed conversion. Measured first-frame ratios:
//!    0.997–1.005 (xTB), 0.999–1.002 (DFT). The **last** frame cannot be the witness: a real
//!    endpoint already sits at 0.95–1.50 of the TS (the HCOH B end: 1.50). The first and last frames
//!    come from one file in one format, so the first frame's check covers the last.
//!
//!    There is **no Δ threshold**: the first DFT step lies 0.29–0.45 Å from the TS (xTB ≤ 0.089 Å),
//!    so `mo::classify_geometry`'s Δ ≥ 0.5 Å "Mismatch" branch is not used here.
//!
//! Before the unit witness, two checks that keep the answer the file's own:
//! - **the whole file is read** ([`IrcEndError::Unread`]): only blank lines may follow the last frame.
//!   `XyzFile::parse` stops at the first line that is not a count line, so a blank line between two
//!   frames would otherwise make an earlier frame the "last" one;
//! - **every coordinate is finite** ([`IrcEndError::NonFinite`]), in every frame and in the TS: a
//!   `NaN` would be served as an endpoint, or reach the ratio's sort, which cannot order it.
//!
//! After it, **the end is not the TS** (decision E10, [`IrcEndError::EndIsTs`]): the last frame
//! within [`END_IS_TS_ANG`] of the TS in every interatomic distance is refused. ORCA's `_trj` does
//! not hold the TS (measured, `wiki/orca/irc.md`), so this closes a "TS served as an endpoint" path
//! only.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::elements::z_of;
use super::mo::{median_distance_ratio, within_same_unit_band};
use super::xyz::XyzFile;
use super::ParseError;

/// An IRC direction, as ORCA names it. "F" and "B" mean nothing chemical: the sign relative to the
/// `.hess` mode flipped between the two measured TSs, so neither is "reactant" or "product".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum IrcDirection {
    F,
    B,
}

impl IrcDirection {
    /// The direction's trajectory file in a job directory (basename `input`, as the app writes it).
    pub fn trj_file_name(self) -> &'static str {
        match self {
            IrcDirection::F => "input_IRC_F_trj.xyz",
            IrcDirection::B => "input_IRC_B_trj.xyz",
        }
    }

    /// `F` or `B`, as the source grammar writes it.
    pub fn letter(self) -> &'static str {
        match self {
            IrcDirection::F => "F",
            IrcDirection::B => "B",
        }
    }

    /// ORCA's heading text for the direction.
    fn heading(self) -> &'static str {
        match self {
            IrcDirection::F => "FORWARD IRC",
            IrcDirection::B => "BACKWARD IRC",
        }
    }
}

/// How one IRC direction ended, read from its heading and banner in `output.out`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrcEndVerdict {
    /// `THE IRC HAS CONVERGED` under the direction's heading.
    Converged,
    /// `MAXIMUM NUMBER OF ITERATIONS REACHED - STOPPING IRC RUN` under the direction's heading. The
    /// end is not a minimum (measured: the HCOH B end lies 0.72 Å from its minimum).
    MaxIterations,
    /// The direction's heading never appears: the direction did not run.
    Absent,
    /// The heading appears with neither banner after it.
    Unknown,
}

/// Both directions' verdicts (parser v8) and each end's detail (parser v9, ADR-029 §2a), stored in
/// `ParsedResults.irc`. The shape is additive: a v8 row (`{"forward":…,"backward":…}`) reads back
/// with its verdicts and both details `None`. No `Eq`: the detail holds `f64`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct IrcSummary {
    pub forward: IrcEndVerdict,
    pub backward: IrcEndVerdict,
    /// The F end's detail from the `IRC PATH SUMMARY` block, or `None`: the block or one of the
    /// F end's checks failed (the reason is a `parse_warnings` entry), or the row predates v9.
    #[serde(default)]
    pub forward_detail: Option<IrcEndDetail>,
    /// The B end's detail, as [`Self::forward_detail`].
    #[serde(default)]
    pub backward_detail: Option<IrcEndDetail>,
}

impl IrcSummary {
    /// The verdicts alone, with no detail (what the banner scan knows).
    pub fn verdicts(forward: IrcEndVerdict, backward: IrcEndVerdict) -> Self {
        IrcSummary { forward, backward, forward_detail: None, backward_detail: None }
    }

    /// The verdict of direction `d`.
    pub fn of(&self, d: IrcDirection) -> IrcEndVerdict {
        match d {
            IrcDirection::F => self.forward,
            IrcDirection::B => self.backward,
        }
    }
}

/// One IRC end as ORCA's `IRC PATH SUMMARY` block prints it (ADR-029 §2a, decision E11), read at
/// parse by [`path_summary::end_details`] after its checks. Energies are Eh, gradients Eh/Bohr: the
/// units come from the block's own literals (rule #11). Measured: `wiki/orca/irc.md`
/// § The IRC PATH SUMMARY block.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct IrcEndDetail {
    /// The end's frame count: the rows on its side of the TS row, which equals its trajectory's
    /// frame count (checked).
    pub frames: u32,
    /// `E(end) − E(TS)` from the block's `E(Eh)` column, Eh. Negative: the end lies below the TS.
    pub end_minus_ts_eh: f64,
    /// The end row's `max(|G|)`, Eh/Bohr.
    pub max_grad_eh_per_bohr: f64,
    /// The end row's `RMS(G)`, Eh/Bohr.
    pub rms_grad_eh_per_bohr: f64,
}

/// The banner that ends a converged direction (measured, `wiki/orca/irc.md`).
const CONVERGED_BANNER: &str = "THE IRC HAS CONVERGED";
/// The banner that ends a direction stopped at `MaxIter` (measured, `wiki/orca/irc.md`).
const MAX_ITERATIONS_BANNER: &str = "MAXIMUM NUMBER OF ITERATIONS REACHED - STOPPING IRC RUN";

/// The direction a line heads, if it is a boxed heading: `*`, then exactly `FORWARD IRC` or
/// `BACKWARD IRC` between blanks, then `*`. Exact, so `Storing full IRC trajectory` and the
/// `IRC PATH SUMMARY` line are not headings.
fn heading_of(line: &str) -> Option<IrcDirection> {
    let inner = line.trim().strip_prefix('*')?.strip_suffix('*')?.trim();
    [IrcDirection::F, IrcDirection::B].into_iter().find(|d| inner == d.heading())
}

/// The verdict a line carries, if it is a banner.
fn banner_of(line: &str) -> Option<IrcEndVerdict> {
    if line.contains(MAX_ITERATIONS_BANNER) {
        Some(IrcEndVerdict::MaxIterations)
    } else if line.contains(CONVERGED_BANNER) {
        Some(IrcEndVerdict::Converged)
    } else {
        None
    }
}

/// The per-direction verdict, built line by line from a streamed output.
#[derive(Debug, Clone, Copy)]
pub struct IrcBannerScan {
    /// The direction whose heading was seen last and whose banner has not been seen yet.
    open: Option<IrcDirection>,
    summary: IrcSummary,
}

impl Default for IrcBannerScan {
    fn default() -> Self {
        IrcBannerScan {
            open: None,
            summary: IrcSummary::verdicts(IrcEndVerdict::Absent, IrcEndVerdict::Absent),
        }
    }
}

impl IrcBannerScan {
    /// Feed one output line. A heading opens its direction (`Unknown` until its banner); a banner
    /// closes the open direction with its verdict; a banner with no open direction is not assigned.
    /// A heading seen twice (a multi-step output) is judged by its last occurrence.
    pub fn feed(&mut self, line: &str) {
        if let Some(d) = heading_of(line) {
            self.open = Some(d);
            *self.slot(d) = IrcEndVerdict::Unknown;
        } else if let Some(v) = banner_of(line) {
            if let Some(d) = self.open.take() {
                *self.slot(d) = v;
            }
        }
    }

    fn slot(&mut self, d: IrcDirection) -> &mut IrcEndVerdict {
        match d {
            IrcDirection::F => &mut self.summary.forward,
            IrcDirection::B => &mut self.summary.backward,
        }
    }

    /// The verdicts after the last line.
    pub fn finish(self) -> IrcSummary {
        self.summary
    }
}

/// An IRC end's geometry: the last frame of its trajectory, Å, checked against the TS.
#[derive(Debug, Clone, PartialEq)]
pub struct IrcEndpoint {
    pub elements: Vec<String>,
    pub xyz_angstrom: Vec<[f64; 3]>,
    /// The number of frames in the trajectory.
    pub frames: usize,
    /// The unit witness: the first frame's median interatomic-distance ratio to the TS.
    pub first_frame_ratio: f64,
}

/// The last frame is the TS when no interatomic distance differs from the TS's by more than this, Å
/// (decision E10: max |Δd| over all pairs).
pub const END_IS_TS_ANG: f64 = 1e-3;

/// Why an IRC end has no geometry. [`IrcEndError::Absent`], [`IrcEndError::UnitCheck`] and
/// [`IrcEndError::EndIsTs`] are R4 reasons of their own (`IrcEndAbsent`, `IrcUnitCheck`,
/// `IrcEndIsTs`); the rest is a reader failure.
#[derive(Debug, thiserror::Error)]
pub enum IrcEndError {
    #[error("`{file}` is not in the job directory")]
    Absent { file: &'static str },
    #[error("`{file}`: {source}")]
    Read { file: &'static str, source: ParseError },
    #[error("`{file}` holds no frame")]
    NoFrames { file: &'static str },
    /// The tokenizer stopped before the end of the file: line `line` is not blank and was not read.
    #[error("`{file}` is not read to its end: line {line}, after the last frame read, is not blank, so what follows it would be lost")]
    Unread { file: &'static str, line: usize },
    /// A coordinate that is not a finite number: in frame `frame` of the trajectory, or (`frame`
    /// `None`) in the TS.
    #[error("{} has a coordinate that is not a finite number at atom {atom}", frame.map_or("the TS".to_string(), |f| format!("frame {f} of `{file}`")))]
    NonFinite { file: &'static str, frame: Option<usize>, atom: usize },
    #[error("frame {frame} of `{file}` has {got} atoms, the TS has {want}")]
    AtomCount { file: &'static str, frame: usize, got: usize, want: usize },
    #[error("frame {frame} of `{file}`: atom {atom} is {got}, the TS has {want}")]
    Element { file: &'static str, frame: usize, atom: usize, got: String, want: String },
    /// The first frame's median distance ratio to the TS is outside [0.92, 1.08], or no atom pair
    /// of the TS is longer than 0.9 Å, so the ratio cannot be taken (`None`).
    #[error("the first frame's interatomic distances are {} the TS's, outside [0.92, 1.08] (≈1.889 or ≈0.529 is the Bohr↔Å signature of a missed conversion)", ratio.map_or("not comparable with (no TS pair longer than 0.9 Å)".to_string(), |r| format!("{r:.4}×")))]
    UnitCheck { ratio: Option<f64> },
    /// The last frame's interatomic distances are all within [`END_IS_TS_ANG`] of the TS's
    /// (`max_delta`, Å): the end is the TS itself.
    #[error("the last frame is the TS: no interatomic distance differs from the TS's by more than {max_delta:.2e} Å (within {END_IS_TS_ANG} Å)")]
    EndIsTs { max_delta: f64 },
}

/// Read direction `d`'s endpoint from `dir` and check it against the TS (`ts_elements`,
/// `ts_xyz_angstrom`: the IRC job's `final_geometry`). A missing file is [`IrcEndError::Absent`].
pub fn read_endpoint(
    dir: &Path,
    d: IrcDirection,
    ts_elements: &[String],
    ts_xyz_angstrom: &[[f64; 3]],
) -> Result<IrcEndpoint, IrcEndError> {
    let file = d.trj_file_name();
    let path = dir.join(file);
    if !path.is_file() {
        return Err(IrcEndError::Absent { file });
    }
    let xyz = XyzFile::from_path(&path).map_err(|source| IrcEndError::Read { file, source })?;
    endpoint_of(&xyz, file, ts_elements, ts_xyz_angstrom)
}

/// The pure core of [`read_endpoint`]: the post-conditions on a tokenized trajectory, then its last
/// frame. In order: the whole file was read; every frame has the TS's atoms in its order, and every
/// coordinate (the TS's included) is finite; the first frame passes the unit witness; the last frame
/// is not the TS.
pub fn endpoint_of(
    xyz: &XyzFile,
    file: &'static str,
    ts_elements: &[String],
    ts_xyz_angstrom: &[[f64; 3]],
) -> Result<IrcEndpoint, IrcEndError> {
    if let Some(line) = xyz.first_unread_line() {
        return Err(IrcEndError::Unread { file, line });
    }
    if let Some(atom) = first_non_finite(ts_xyz_angstrom) {
        return Err(IrcEndError::NonFinite { file, frame: None, atom });
    }
    let frames = xyz.frames_witness();
    let n = ts_elements.len();
    for (fi, (elements, coords, _)) in frames.iter().enumerate() {
        if elements.len() != n {
            return Err(IrcEndError::AtomCount { file, frame: fi, got: elements.len(), want: n });
        }
        for (ai, (got, want)) in elements.iter().zip(ts_elements).enumerate() {
            if z_of(got).is_none() || z_of(got) != z_of(want) {
                return Err(IrcEndError::Element { file, frame: fi, atom: ai, got: got.clone(), want: want.clone() });
            }
        }
        if let Some(atom) = first_non_finite(coords) {
            return Err(IrcEndError::NonFinite { file, frame: Some(fi), atom });
        }
    }
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else {
        return Err(IrcEndError::NoFrames { file });
    };
    let ratio = first_frame_ratio(&first.1, ts_xyz_angstrom);
    let Some(first_frame_ratio) = ratio.filter(|r| within_same_unit_band(*r)) else {
        return Err(IrcEndError::UnitCheck { ratio });
    };
    let max_delta = max_distance_change(&last.1, ts_xyz_angstrom);
    if max_delta <= END_IS_TS_ANG {
        return Err(IrcEndError::EndIsTs { max_delta });
    }
    Ok(IrcEndpoint { elements: last.0.clone(), xyz_angstrom: last.1.clone(), frames: frames.len(), first_frame_ratio })
}

/// The index of the first atom with a coordinate that is not finite.
fn first_non_finite(coords: &[[f64; 3]]) -> Option<usize> {
    coords.iter().position(|c| !c.iter().all(|v| v.is_finite()))
}

/// Every interatomic pair `(i, j)`, `i < j`, of `n` atoms.
fn pairs(n: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..n).flat_map(move |i| ((i + 1)..n).map(move |j| (i, j)))
}

/// The median ratio of `frame`'s interatomic distances to the TS's, over the pairs whose TS
/// distance is > 0.9 Å; `None` when no pair qualifies. Both geometries are Å, finite, and have the
/// same atom count (checked by the caller).
fn first_frame_ratio(frame: &[[f64; 3]], ts: &[[f64; 3]]) -> Option<f64> {
    let n = ts.len().min(frame.len());
    let pairs: Vec<(f64, f64)> = pairs(n).map(|(i, j)| (dist(frame[i], frame[j]), dist(ts[i], ts[j]))).collect();
    median_distance_ratio(&pairs)
}

/// max |Δd| over every interatomic pair, `frame` against the TS, Å (0 with fewer than two atoms).
fn max_distance_change(frame: &[[f64; 3]], ts: &[[f64; 3]]) -> f64 {
    let n = ts.len().min(frame.len());
    pairs(n).map(|(i, j)| (dist(frame[i], frame[j]) - dist(ts[i], ts[j])).abs()).fold(0.0, f64::max)
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

pub mod path_summary;

#[cfg(test)]
pub(crate) mod tests;
