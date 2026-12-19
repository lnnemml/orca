//! The IRC end's detail (ADR-029 §2a, decision E11): ORCA's `IRC PATH SUMMARY` block, read in the
//! one streamed pass over `output.out` ([`PathSummaryScan`], rule #5), then checked against the two
//! trajectories ([`end_details`]). Measured: `wiki/orca/irc.md` § The IRC PATH SUMMARY block.
//!
//! # The block (measured on 8 outputs, identical layout for xTB, DFT and `! OptTS IRC`)
//! ```text
//!                        IRC PATH SUMMARY
//! ---------------------------------------------------------------
//! All gradients are in Eh/Bohr.
//!
//! Step        E(Eh)      dE(kcal/mol)  max(|G|)   RMS(G)
//!    1        -5.503996   -73.181350    0.002811  0.001412
//!   21        -5.387374    0.000000    0.000060  0.000034 <= TS
//!   41        -5.471992   -53.098755    0.002554  0.001419
//! ```
//! Rows run B reversed (the B end first), the TS (tagged ` <= TS`), then F (the F end last). A
//! forward-only run has the TS as row 1, so the first row is a B end only when the TS is not on it.
//! `dE` is `(E − E_TS) × 627.508` kcal/mol (ORCA's print factor, measured). The columns shift when
//! |dE| ≥ 10, so a row is split on whitespace, never sliced by column; the block ends at the first
//! line that is not a row.
//!
//! # The checks (rule #9)
//! **Block-level** ([`BlockCheck`]; a failure leaves both details `None`): exactly one block; the
//! block terminated by a line that is not a row (an output that ends inside the rows is cut, and
//! its last row may be cut mid-number); the literal `All gradients are in Eh/Bohr.`; a column
//! header carrying `E(Eh)` and `dE(kcal/mol)`; exactly one row tagged ` <= TS`; `Step` running 1..N
//! without a gap. The units are the file's
//! literals (rule #11): energies stay Eh, gradients Eh/Bohr, and the kcal/mol column is only checked.
//!
//! **Per end** ([`EndCheck`]; a failure leaves that end's detail `None`, its verdict kept):
//! 1. the direction ran (verdict not `Absent`). This one failure writes **no** warning (ADR-029
//!    E12): the `Absent` verdict already records "not run", and a warning would be listed by
//!    `get_results` and the results card as a parse problem on every forward-only run;
//! 2. the TS row index `t` is pinned to the trajectories: `t == |B trj|` and `N − 1 − t == |F trj|`
//!    (a missing file counts 0; both must hold for either end);
//! 3. the end row is row 0 for B, only when `t > 0`, and row `N − 1` for F, only when `N − 1 > t`;
//! 4. the end row's `E(Eh)` equals the last frame of the end's **own** trajectory, rounded to 6
//!    decimals;
//! 5. the TS row's `dE` is exactly `0.000000`;
//! 6. `|dE − (E_end − E_TS) × ORCA_IRC_DE_FACTOR| < 1e-3` kcal/mol.
//!
//! The TS row's own gradient is never read as data: the forward-only run printed `0.000000` there
//! although the SCF gradient at the TS was 5e-5 (measured).

use std::path::Path;

use super::{IrcDirection, IrcEndDetail, IrcEndVerdict, IrcSummary};
use crate::parse::xyz::XyzFile;

/// ORCA's factor from Eh to the printed `dE(kcal/mol)` column: 627.508 (best fit 627.5081 against the
/// 12-decimal trajectory energies, residual 1.3e-5 kcal; CODATA 627.5095 leaves 1.6e-4). Used only by
/// the cross-check (check 6), never to display a value: the app converts with
/// `units::HARTREE_TO_KCAL_MOL`, which would fail the check above |ΔE| ≈ 0.6 Eh.
pub const ORCA_IRC_DE_FACTOR: f64 = 627.508;

/// The cross-check's budget, kcal/mol. The 6-decimal `E` column alone costs up to 6.4e-4 kcal at
/// |ΔE| = 0.12 Eh; the measured worst residual at 627.508 is 6.21e-4.
pub const DE_CROSS_CHECK_KCAL_MOL: f64 = 1e-3;

/// The block's title line, trimmed.
const TITLE: &str = "IRC PATH SUMMARY";
/// The gradient-unit literal, trimmed (rule #11: the unit is the file's).
const EH_PER_BOHR: &str = "All gradients are in Eh/Bohr.";
/// The column-header literals that fix the energy units.
const E_COLUMN: &str = "E(Eh)";
const DE_COLUMN: &str = "dE(kcal/mol)";
/// How many non-row lines may follow the title before the first row (measured: 4 — the rule, the
/// unit line, a blank, the column header). Past this with no row, the block has no rows.
const HEADER_MAX_LINES: u8 = 8;

/// The prefix of the one `parse_warnings` entry a block-level failure records.
pub const BLOCK_WARNING_PREFIX: &str = "IRC end detail (F and B) not read: ";

/// The prefix of the `parse_warnings` entry a failed check of direction `d` records.
pub fn end_warning_prefix(d: IrcDirection) -> String {
    format!("IRC end detail ({}) not read: ", d.letter())
}

/// One row of the block, as printed: `Step`, `E(Eh)`, `dE(kcal/mol)`, `max(|G|)`, `RMS(G)`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PathRow {
    step: u32,
    e_eh: f64,
    de_kcal_mol: f64,
    max_grad_eh_per_bohr: f64,
    rms_grad_eh_per_bohr: f64,
}

/// A row, and whether it carries the ` <= TS` tag: five whitespace tokens (an unsigned step and four
/// finite numbers), optionally followed by exactly `<=` `TS`. Anything else is not a row.
fn parse_row(line: &str) -> Option<(PathRow, bool)> {
    let mut tokens = line.split_whitespace();
    let step = tokens.next()?.parse::<u32>().ok()?;
    let mut number = || tokens.next()?.parse::<f64>().ok().filter(|v| v.is_finite());
    let row = PathRow {
        step,
        e_eh: number()?,
        de_kcal_mol: number()?,
        max_grad_eh_per_bohr: number()?,
        rms_grad_eh_per_bohr: number()?,
    };
    match (tokens.next(), tokens.next(), tokens.next()) {
        (None, _, _) => Some((row, false)),
        (Some("<="), Some("TS"), None) => Some((row, true)),
        _ => None,
    }
}

/// Where the scan is relative to a block.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum At {
    #[default]
    Outside,
    /// After the title, before the first row; `lines` non-row lines seen.
    Header { lines: u8 },
    Rows,
}

/// The block, built line by line from the streamed output. Fixed-size state: the header flags, the
/// first row, the TS row (with the count of TS tags), the running last row, the row counter, the
/// first `Step` gap and the block count. It never holds the file.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PathSummaryScan {
    at: At,
    blocks: u32,
    eh_per_bohr: bool,
    columns: bool,
    rows: u32,
    /// The first row whose `Step` is not its 1-based position: `(position, step)`.
    gap: Option<(u32, u32)>,
    first: Option<PathRow>,
    /// The first tagged row and its 0-based index.
    ts: Option<(u32, PathRow)>,
    ts_tags: u32,
    last: Option<PathRow>,
}

impl PathSummaryScan {
    /// Feed one output line.
    pub fn feed(&mut self, line: &str) {
        if line.trim() == TITLE {
            self.blocks = self.blocks.saturating_add(1);
            self.at = At::Header { lines: 0 };
            return;
        }
        match self.at {
            At::Outside => {}
            At::Header { lines } => {
                if let Some((row, tagged)) = parse_row(line) {
                    self.at = At::Rows;
                    self.push(row, tagged);
                } else if lines >= HEADER_MAX_LINES {
                    self.at = At::Outside;
                } else {
                    self.at = At::Header { lines: lines + 1 };
                    let text = line.trim();
                    if text == EH_PER_BOHR {
                        self.eh_per_bohr = true;
                    } else if text.split_whitespace().next() == Some("Step") {
                        self.columns = [E_COLUMN, DE_COLUMN].iter().all(|c| text.split_whitespace().any(|t| t == *c));
                    }
                }
            }
            At::Rows => match parse_row(line) {
                Some((row, tagged)) => self.push(row, tagged),
                None => self.at = At::Outside,
            },
        }
    }

    fn push(&mut self, row: PathRow, tagged: bool) {
        self.rows = self.rows.saturating_add(1);
        if row.step != self.rows && self.gap.is_none() {
            self.gap = Some((self.rows, row.step));
        }
        if self.first.is_none() {
            self.first = Some(row);
        }
        if tagged {
            self.ts_tags = self.ts_tags.saturating_add(1);
            if self.ts.is_none() {
                self.ts = Some((self.rows - 1, row));
            }
        }
        self.last = Some(row);
    }

    /// The block after the last line, or the first block-level check it fails, in the order of
    /// [`BlockCheck`].
    pub fn finish(self) -> Result<PathBlock, BlockCheck> {
        if self.blocks != 1 {
            return Err(BlockCheck::Blocks { found: self.blocks });
        }
        if self.at == At::Rows {
            return Err(BlockCheck::Unterminated { rows: self.rows });
        }
        if !self.eh_per_bohr {
            return Err(BlockCheck::GradientUnit);
        }
        if !self.columns {
            return Err(BlockCheck::ColumnHeader);
        }
        if self.ts_tags != 1 {
            return Err(BlockCheck::TsTags { found: self.ts_tags });
        }
        if let Some((row, step)) = self.gap {
            return Err(BlockCheck::StepGap { row, step });
        }
        match (self.first, self.ts, self.last) {
            (Some(first), Some((ts_index, ts)), Some(last)) => Ok(PathBlock { rows: self.rows, ts_index, first, ts, last }),
            // One TS tag means at least one row, so this is not reached; it stays a named failure.
            _ => Err(BlockCheck::TsTags { found: self.ts_tags }),
        }
    }
}

/// A block that passed the block-level checks: `rows` rows, the TS at 0-based `ts_index`
/// (`ts_index < rows`), and the three rows an end's detail needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathBlock {
    rows: u32,
    ts_index: u32,
    first: PathRow,
    ts: PathRow,
    last: PathRow,
}

/// A block-level check that failed: both ends' detail is `None`.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum BlockCheck {
    #[error("expected exactly one `IRC PATH SUMMARY` block, found {found}")]
    Blocks { found: u32 },
    /// The output ends inside the rows, after row `rows`: the block is cut, and its last row may be
    /// cut mid-number (`0.000498` read as `0.0004`).
    #[error("the output ends inside the block's rows, after row {rows}, with no line after them: the block is cut")]
    Unterminated { rows: u32 },
    #[error("the line `All gradients are in Eh/Bohr.` is missing, so the gradient unit is not the file's")]
    GradientUnit,
    #[error("the column header does not carry both `E(Eh)` and `dE(kcal/mol)`, so the energy units are not the file's")]
    ColumnHeader,
    #[error("expected exactly one row tagged ` <= TS`, found {found}")]
    TsTags { found: u32 },
    #[error("`Step` does not run 1..N: row {row} is numbered {step}")]
    StepGap { row: u32, step: u32 },
}

/// One direction's trajectory as the per-end checks need it: its frame count and its last frame's
/// energy. Read by [`read_trj`].
#[derive(Debug, Clone, PartialEq)]
pub enum TrjRead {
    /// The file is not in the job directory: 0 frames.
    Missing,
    Frames { count: u32, last_energy_eh: Option<f64> },
    /// The file could not be read, or not to its end: its frame count is unknown.
    Unreadable(String),
}

/// Direction `d`'s trajectory in `dir`, read whole by the shared [`XyzFile`] under its cap. A read
/// error, or a file not read to its end (its count would be short), is [`TrjRead::Unreadable`].
pub fn read_trj(dir: &Path, d: IrcDirection) -> TrjRead {
    let path = dir.join(d.trj_file_name());
    if !path.is_file() {
        return TrjRead::Missing;
    }
    match XyzFile::from_path(&path) {
        Ok(xyz) => trj_of(&xyz),
        Err(e) => TrjRead::Unreadable(e.to_string()),
    }
}

/// The pure core of [`read_trj`].
pub fn trj_of(xyz: &XyzFile) -> TrjRead {
    if let Some(line) = xyz.first_unread_line() {
        return TrjRead::Unreadable(format!("not read to its end: line {line}, after the last frame read, is not blank"));
    }
    match u32::try_from(xyz.frame_count()) {
        Ok(count) => TrjRead::Frames { count, last_energy_eh: xyz.last_frame_energy() },
        Err(_) => TrjRead::Unreadable(format!("{} frames", xyz.frame_count())),
    }
}

impl TrjRead {
    fn count(&self, d: IrcDirection) -> Result<u32, EndCheck> {
        match self {
            TrjRead::Missing => Ok(0),
            TrjRead::Frames { count, .. } => Ok(*count),
            TrjRead::Unreadable(reason) => Err(EndCheck::TrjUnreadable { file: d.trj_file_name(), reason: reason.clone() }),
        }
    }

    fn last_energy_eh(&self) -> Option<f64> {
        match self {
            TrjRead::Frames { last_energy_eh, .. } => *last_energy_eh,
            TrjRead::Missing | TrjRead::Unreadable(_) => None,
        }
    }
}

/// A per-end check that failed: that end's detail is `None`, its verdict kept.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EndCheck {
    #[error("the direction did not run (verdict absent)")]
    Absent,
    #[error("`{file}` could not be read ({reason}), so the TS row cannot be pinned to the trajectories")]
    TrjUnreadable { file: &'static str, reason: String },
    #[error("the TS row is not pinned to the trajectories: it is row {} of {rows}, with {ts_index} rows before it and {} after, but `input_IRC_B_trj.xyz` has {b_frames} frames and `input_IRC_F_trj.xyz` {f_frames}", ts_index + 1, rows.saturating_sub(ts_index + 1))]
    TsIndex { rows: u32, ts_index: u32, b_frames: u32, f_frames: u32 },
    #[error("the block has no row on this side of the TS row")]
    NoEndRow,
    #[error("the end row's E(Eh) {row:.6} is not the last frame of `{file}` rounded to 6 decimals ({})", trj.map_or("no energy in its comment".to_string(), |e| format!("{e:.12}")))]
    TrjEnergy { file: &'static str, row: f64, trj: Option<f64> },
    #[error("the TS row's dE is {de:.6}, not 0.000000")]
    TsDe { de: f64 },
    #[error("the end row's dE {de:.6} kcal/mol differs from (E_end − E_TS) × 627.508 = {recomputed:.6} by {residual:.2e}, over the 1e-3 budget")]
    CrossCheck { de: f64, recomputed: f64, residual: f64 },
}

/// An energy rounded to the block's 6 decimals, in µEh (an integer held as `f64`, exact far beyond
/// any molecular energy). The trajectory carries 11–12 decimals, the block 6: they are compared
/// after rounding, never as floats.
fn micro_eh(e: f64) -> f64 {
    (e * 1e6).round()
}

/// Direction `d`'s end row and its frame count, located relative to the TS row, never by position
/// alone: B is row 0 with the `t` rows before the TS, only when `t > 0`; F is row `N − 1` with the
/// `N − 1 − t` rows after it, only when there are any. A forward-only run (the TS on row 1) has no B
/// end row.
fn end_row(d: IrcDirection, block: &PathBlock) -> Option<(PathRow, u32)> {
    let (t, after) = (block.ts_index, block.rows - 1 - block.ts_index);
    match d {
        IrcDirection::B if t > 0 => Some((block.first, t)),
        IrcDirection::F if after > 0 => Some((block.last, after)),
        _ => None,
    }
}

/// Direction `d`'s end detail from a block that passed, or the first per-end check it fails (in the
/// order of the module docs).
fn end_detail(d: IrcDirection, verdict: IrcEndVerdict, block: &PathBlock, b: &TrjRead, f: &TrjRead) -> Result<IrcEndDetail, EndCheck> {
    // 1. The direction ran.
    if verdict == IrcEndVerdict::Absent {
        return Err(EndCheck::Absent);
    }
    // 2. The TS index is pinned to both trajectories' frame counts.
    let (b_frames, f_frames) = (b.count(IrcDirection::B)?, f.count(IrcDirection::F)?);
    let (rows, t) = (block.rows, block.ts_index);
    let after = rows - 1 - t;
    if t != b_frames || after != f_frames {
        return Err(EndCheck::TsIndex { rows, ts_index: t, b_frames, f_frames });
    }
    // 3. The end row, located relative to the TS row; its frames are the rows on its side.
    let (end, frames) = end_row(d, block).ok_or(EndCheck::NoEndRow)?;
    // 4. The end row is the last frame of the end's own trajectory.
    let own = match d {
        IrcDirection::B => b,
        IrcDirection::F => f,
    };
    let trj = own.last_energy_eh();
    if trj.map(micro_eh) != Some(micro_eh(end.e_eh)) {
        return Err(EndCheck::TrjEnergy { file: d.trj_file_name(), row: end.e_eh, trj });
    }
    // 5. The TS row is the dE reference.
    if block.ts.de_kcal_mol != 0.0 {
        return Err(EndCheck::TsDe { de: block.ts.de_kcal_mol });
    }
    // 6. The printed dE is (E_end − E_TS) at ORCA's factor.
    let end_minus_ts_eh = end.e_eh - block.ts.e_eh;
    let recomputed = end_minus_ts_eh * ORCA_IRC_DE_FACTOR;
    let residual = (end.de_kcal_mol - recomputed).abs();
    if !(residual < DE_CROSS_CHECK_KCAL_MOL) {
        return Err(EndCheck::CrossCheck { de: end.de_kcal_mol, recomputed, residual });
    }
    Ok(IrcEndDetail {
        frames,
        end_minus_ts_eh,
        max_grad_eh_per_bohr: end.max_grad_eh_per_bohr,
        rms_grad_eh_per_bohr: end.rms_grad_eh_per_bohr,
    })
}

/// The verdicts with each end's detail, plus one `parse_warnings` entry per failure: one for a
/// failed block-level check (both details `None`), else one per end whose check failed — except a
/// direction that did not run ([`EndCheck::Absent`]), whose detail is `None` with no warning (E12).
/// The verdicts are returned unchanged.
pub fn end_details(
    verdicts: IrcSummary,
    block: &Result<PathBlock, BlockCheck>,
    b: &TrjRead,
    f: &TrjRead,
) -> (IrcSummary, Vec<String>) {
    let mut out = IrcSummary::verdicts(verdicts.forward, verdicts.backward);
    let block = match block {
        Ok(block) => block,
        Err(check) => return (out, vec![format!("{BLOCK_WARNING_PREFIX}{check}")]),
    };
    let mut warnings = Vec::new();
    for d in [IrcDirection::F, IrcDirection::B] {
        let detail = match end_detail(d, verdicts.of(d), block, b, f) {
            Ok(detail) => Some(detail),
            // E12: not run is the verdict's to say, not a parse problem.
            Err(EndCheck::Absent) => None,
            Err(check) => {
                warnings.push(format!("{}{check}", end_warning_prefix(d)));
                None
            }
        };
        match d {
            IrcDirection::F => out.forward_detail = detail,
            IrcDirection::B => out.backward_detail = detail,
        }
    }
    (out, warnings)
}

#[cfg(test)]
mod tests;
