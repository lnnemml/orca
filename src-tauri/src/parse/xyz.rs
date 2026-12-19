//! Reader for ORCA's `_trj.xyz` (optimization/scan trajectory) and `.xyz` (final
//! geometry) — the third artifact reader (ADR-012), on the [`property`](super::property)
//! template: two layers, typestate (`parse → verify(reference) → Verified`),
//! post-conditions-as-errors, units by type.
//!
//! # Format
//! Multi-frame xmol xyz: `natom`, a comment line, `natom` atom rows (`SYM x y z`),
//! repeated. A `.xyz` is just a one-frame trajectory — the **same** reader.
//!
//! # Units — Ångström (measured, `parse-sources.md`)
//! Coordinates are Å, so [`Angstrom::from_angstrom`] (no conversion). But the rule
//! #11 geometry post-condition still runs: this is exactly where `from_angstrom`
//! is the *right* choice, and a test proves the *wrong* one (`from_bohr`) is
//! rejected — otherwise "units by type" would be untested for the identity case.
//!
//! # Comment line (measured, not assumed)
//! Verbatim, on every frame of every job type (Opt / GOAT / scan) and on `.xyz`:
//! `Coordinates from ORCA-job input E <energy>` — the frame energy in Eh after
//! `" E "`. Parsed to `Option<f64>` ([`Frame::energy_eh`]); a line that does not
//! match yields `None`, never a failure.
//!
//! # Not scan points
//! A relaxed scan's `_trj.xyz` has one frame **per optimization cycle** (26 for a
//! 6-point scan — measured), not per scan point. This reader exposes *frames*, never
//! "scan points". The scan-specific `.allxyz` / `.relaxscan*.dat` are Phase 4.5 and
//! out of scope; `.allxyz` (a `>`-separated, differently-commented format) is not
//! fed to this reader.

use std::path::Path;

use serde::Serialize;

use orcastudio_core::ids::{IndexMap, OrcaIndex};

use super::elements::{strip_fragment_suffix, z_of};
use super::units::Angstrom;
use super::{ParseError, ReferenceGeometry};

/// A trajectory grows with optimization cycles — the one artifact that scales with
/// run length. Measured frames are small (5–26); 64 MB is a wide cap (rule #5).
const MAX_BYTES: u64 = 64 * 1024 * 1024;

const GEOMETRY_TOL_ANGSTROM: f64 = 1e-4;

// --------------------------------------------------------------------------- //
// Layer 1 — generic tokenizer                                                   //
// --------------------------------------------------------------------------- //

#[derive(Clone, Debug)]
struct RawFrame {
    comment: String,
    atoms: Vec<(String, [f64; 3])>,
}

/// A parsed multi-frame xyz. Unverified.
#[derive(Clone, Debug)]
pub struct XyzFile {
    frames: Vec<RawFrame>,
    /// The 1-based number of the first non-blank line the tokenizer did not read, `None` when only
    /// blank lines follow the last frame ([`Self::first_unread_line`]).
    first_unread_line: Option<usize>,
}

impl XyzFile {
    pub fn from_path(path: &Path) -> Result<Self, ParseError> {
        let meta = std::fs::metadata(path).map_err(|e| ParseError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        if meta.len() > MAX_BYTES {
            return Err(ParseError::TooLarge {
                artifact: "xyz",
                bytes: meta.len(),
                cap: MAX_BYTES,
            });
        }
        let text = std::fs::read_to_string(path).map_err(|e| ParseError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        Self::parse(&text)
    }

    /// Tokenize the multi-frame grammar: `natom` / comment / `natom` rows, repeated.
    /// A malformed count line ends parsing gracefully (whatever frames were read
    /// stand); zero frames is caught by [`Self::verify`]. Where it ended is kept: a
    /// reader that must have the whole file asks [`Self::first_unread_line`].
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let lines: Vec<&str> = text.lines().collect();
        let mut frames = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            let Ok(natom) = lines[i].trim().parse::<usize>() else {
                // trailing blank line(s) or a non-count line → stop.
                break;
            };
            let comment_idx = i + 1;
            if comment_idx + natom >= lines.len() + 1 && comment_idx >= lines.len() {
                break;
            }
            let comment = lines.get(comment_idx).unwrap_or(&"").to_string();
            let mut atoms = Vec::with_capacity(natom);
            for k in 0..natom {
                let Some(row) = lines.get(comment_idx + 1 + k) else { break };
                let toks: Vec<&str> = row.split_whitespace().collect();
                if toks.len() < 4 {
                    break;
                }
                let sym = strip_fragment_suffix(toks[0]).to_string();
                let (Ok(x), Ok(y), Ok(z)) =
                    (toks[1].parse(), toks[2].parse(), toks[3].parse())
                else {
                    break;
                };
                atoms.push((sym, [x, y, z]));
            }
            if atoms.len() != natom {
                return Err(ParseError::Malformed {
                    field: "xyz frame".into(),
                    detail: format!("declared {natom} atoms, parsed {}", atoms.len()),
                });
            }
            frames.push(RawFrame { comment, atoms });
            i = comment_idx + 1 + natom;
        }
        let first_unread_line =
            lines.get(i..).and_then(|rest| rest.iter().position(|l| !l.trim().is_empty())).map(|p| i + p + 1);
        Ok(XyzFile { frames, first_unread_line })
    }

    /// The 1-based number of the first non-blank line after the last frame read, or `None` when the
    /// whole text was read (only blank lines may follow the last frame). [`Self::parse`] stops at the
    /// first line that is not a count line, so a blank line inserted between two frames ends it
    /// there and the frames after it are silently not read; a reader whose answer depends on the
    /// LAST frame (`irc::endpoint_of`) refuses such a file through this.
    pub fn first_unread_line(&self) -> Option<usize> {
        self.first_unread_line
    }

    /// Cartesian distance (Å) between two 0-based atoms of a single frame — a
    /// **witness** for the relaxed-scan coordinate cross-check (`relaxscan.rs`),
    /// which uses each point geometry to confirm the `.dat` coordinate's unit at
    /// runtime (rule #11), not as authoritative output. Coordinates are Å by the xyz
    /// format (measured, `parse-sources.md`), so no conversion. `None` if the frame
    /// or an atom index is out of range. Exposed on the **unverified** handle on
    /// purpose: the scan reader is using this file as a measuring stick against which
    /// the `.dat` is checked, exactly as `unknown_block_names` is a diagnostic that
    /// does not need the value-verification typestate.
    pub fn pair_distance_angstrom(&self, frame: usize, i: usize, j: usize) -> Option<f64> {
        let f = self.frames.get(frame)?;
        let a = f.atoms.get(i)?.1;
        let b = f.atoms.get(j)?.1;
        Some(((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt())
    }

    /// The first frame's `(elements, Å coords)` — for the scan-profile viewer
    /// (`read_scan_geometries` loads each relaxed-scan point `input.NNN.xyz`). A
    /// **witness** read on the unverified handle, like [`Self::pair_distance_angstrom`]:
    /// a scan point geometry is DISPLAY data whose element-order identity is checked at
    /// the UI boundary (`elementsAgree`, exactly as the trajectory does), NOT
    /// authoritative parsed output — so it does not go through the reference-based
    /// geometry post-condition, which fails **by design** here (a relaxed-scan point is
    /// not the input geometry). Coordinates are Å by the xyz format. `None` if empty.
    pub fn first_frame(&self) -> Option<(Vec<String>, Vec<[f64; 3]>)> {
        let f = self.frames.first()?;
        let elements = f.atoms.iter().map(|(s, _)| s.clone()).collect();
        let coords = f.atoms.iter().map(|(_, xyz)| *xyz).collect();
        Some((elements, coords))
    }

    /// The first frame's comment-line energy (Eh) — a witness read, like
    /// [`Self::first_frame`]. `None` if there is no frame or the comment carried no
    /// number. Used by the NEB reader for the converged-TS energy (`… E <energy>`).
    pub fn first_frame_energy(&self) -> Option<f64> {
        parse_comment_energy(&self.frames.first()?.comment)
    }

    /// The number of frames read.
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// The last frame's comment-line energy (Eh), the sibling of [`Self::first_frame_energy`]:
    /// `None` if there is no frame or the comment carried no number. Used by the IRC PATH SUMMARY
    /// check (`irc::path_summary`): an end row's `E(Eh)` against its trajectory's last frame.
    pub fn last_frame_energy(&self) -> Option<f64> {
        parse_comment_energy(&self.frames.last()?.comment)
    }

    /// The first frame's raw comment line (line 2 of the xyz). Exposed so a foreign-format
    /// reader can parse its OWN energy convention — e.g. CREST's `energy: <Eh>` comment
    /// (`crest.rs`), which is a DIFFERENT format from ORCA's `E <Eh>` (kept apart, one
    /// parser each — never cross-matched). `None` if there is no frame.
    pub fn first_frame_comment(&self) -> Option<&str> {
        Some(self.frames.first()?.comment.as_str())
    }

    /// Every frame's raw comment line in **file order** — a witness read like
    /// [`Self::first_frame_comment`], for a reader with its own comment convention: GOAT's
    /// `<energy> converged=<bool>` (`mcp/tools/goat.rs`, `wiki/orca/goat.md`). Frame `k` here is
    /// frame `k` of [`Self::frames_witness`], the one `job:<id>/goat:<k>` resolves.
    pub fn frame_comments(&self) -> Vec<&str> {
        self.frames.iter().map(|f| f.comment.as_str()).collect()
    }

    /// Every frame's `(elements, Å coords, comment energy)` in **file order** — the
    /// multi-frame witness sibling of [`Self::first_frame`] + [`Self::first_frame_energy`],
    /// read on the **unverified** handle on purpose. NEB MEP band images
    /// (`input_MEP_trj.xyz`) span reactant→product, so they are DISPLAY data (element
    /// order checked at the UI boundary, exactly like relaxed-scan points), NOT the input
    /// geometry — they must NOT go through the reference-based geometry post-condition
    /// (which fails here **by design**, a band image is not the input). Coordinates are Å.
    pub fn frames_witness(&self) -> Vec<(Vec<String>, Vec<[f64; 3]>, Option<f64>)> {
        self.frames
            .iter()
            .map(|f| {
                let elements = f.atoms.iter().map(|(s, _)| s.clone()).collect();
                let coords = f.atoms.iter().map(|(_, xyz)| *xyz).collect();
                (elements, coords, parse_comment_energy(&f.comment))
            })
            .collect()
    }

    /// Run the post-conditions; only on success return [`Verified`]. Unit 1d adds the
    /// job's `IndexMap<OrcaIndex>`: the per-frame element-order check becomes the map
    /// post-condition (identity map ⇒ the same check on every frame).
    pub fn verify(
        self,
        reference: &ReferenceGeometry,
        map: &IndexMap<OrcaIndex>,
    ) -> Result<Verified, ParseError> {
        if self.frames.is_empty() {
            return Err(ParseError::MissingField("xyz frames (need ≥ 1)".into()));
        }
        // natom constant across all frames.
        let n = self.frames[0].atoms.len();
        if let Some((idx, f)) = self.frames.iter().enumerate().find(|(_, f)| f.atoms.len() != n) {
            return Err(ParseError::LengthMismatch {
                field: format!("frame {idx} atom count"),
                expected: n,
                got: f.atoms.len(),
            });
        }
        // The map post-condition on EVERY frame — the ONE per-atom function the seam
        // touches here. Each frame's element sequence must equal the order the map
        // asserts (map.len() vs frame length is the length guard).
        for (fi, f) in self.frames.iter().enumerate() {
            let z: Vec<u8> = f.atoms.iter().map(|(sym, _)| z_of(sym).unwrap_or(0)).collect();
            super::check_map_order(&z, map, reference, &format!("frame {fi}"))?;
        }
        // geometry post-condition (rule #11) on the FIRST frame, after conversion.
        let mut max_delta = 0.0_f64;
        for ((_, xyz), r) in self.frames[0].atoms.iter().zip(&reference.xyz_angstrom) {
            for k in 0..3 {
                max_delta = max_delta.max((Angstrom::from_angstrom(xyz[k]).angstrom() - r[k]).abs());
            }
        }
        if max_delta >= GEOMETRY_TOL_ANGSTROM {
            return Err(ParseError::GeometryMismatch { max_delta });
        }
        Ok(Verified(self))
    }
}

/// An xyz whose post-conditions passed — the only type exposing frames.
#[derive(Clone, Debug)]
pub struct Verified(XyzFile);

impl Verified {
    /// All frames (Bohr never occurs here; coords are Å). Frames are optimization
    /// cycles for a `_trj.xyz`, a single final geometry for a `.xyz` — **never**
    /// "scan points".
    pub fn frames(&self) -> Vec<Frame> {
        self.0
            .frames
            .iter()
            .map(|f| Frame {
                energy_eh: parse_comment_energy(&f.comment),
                atoms: f
                    .atoms
                    .iter()
                    .map(|(sym, xyz)| FrameAtom {
                        element: sym.clone(),
                        z: z_of(sym).unwrap_or(0),
                        xyz: [
                            Angstrom::from_angstrom(xyz[0]),
                            Angstrom::from_angstrom(xyz[1]),
                            Angstrom::from_angstrom(xyz[2]),
                        ],
                    })
                    .collect(),
            })
            .collect()
    }
}

/// `Coordinates from ORCA-job input E <energy>` → the energy in Eh, or `None`.
fn parse_comment_energy(comment: &str) -> Option<f64> {
    // take the token after the last standalone " E ".
    let toks: Vec<&str> = comment.split_whitespace().collect();
    let pos = toks.iter().rposition(|&t| t == "E")?;
    toks.get(pos + 1)?.parse().ok()
}

// --------------------------------------------------------------------------- //
// Layer 2 — typed values                                                        //
// --------------------------------------------------------------------------- //

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct FrameAtom {
    pub element: String,
    pub z: u8,
    pub xyz: [Angstrom; 3],
}

#[derive(Clone, Debug, Serialize)]
pub struct Frame {
    /// Frame energy in Eh, from the comment line, or `None` if it did not match.
    pub energy_eh: Option<f64>,
    pub atoms: Vec<FrameAtom>,
}

#[cfg(test)]
mod tests;
