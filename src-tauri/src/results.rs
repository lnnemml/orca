//! Persisting parsed `.property.txt` results into the `results` table (Phase 3,
//! ADR-012 + ADR-004).
//!
//! This is the first place per-atom data enters permanent storage, and DB rows
//! outlive the code that wrote them. So the invariant is stricter than "store the
//! numbers": **no per-atom array is stored without the element sequence it was
//! already verified against.** Charges are stored next to their own `elements` /
//! `atomic_numbers`; the gradient next to the element order of the `$Geometry`
//! with its `&GeometryIndex`. There is deliberately **no** position-keyed
//! "result atom" table — that would rebuild the positional identity ADR-010
//! exists to remove, in the one place (persistence) it is hardest to remove
//! later.
//!
//! Shape (ADR-004): a few **narrow typed columns** for the card and future
//! sorting, plus one **JSON column** holding the full structure including the
//! per-atom arrays. Large artifacts stay on disk (paths, not blobs).

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::convergence::{output_scan_of_file, ConvergenceEvent, ConvergenceParser, OptVerdict, OutputScan};
use crate::error::AppError;
use crate::parse::elements::symbol_of;
use crate::parse::hess::HessFile;
use crate::parse::irc::IrcSummary;
use crate::parse::property::{PopulationScheme, PropertyFile, Verified};
use crate::parse::relaxscan::{parse_scan_spec, RelaxScan};
use crate::parse::xyz::XyzFile;
use crate::parse::{derived_identity_ids, identity_map_for, ReferenceGeometry};
use orcastudio_core::ids::{AtomId, IndexMap, OrcaIndex};

/// Bump when the stored JSON shape or the parse semantics change.
/// - v1: property.txt only (unit 3.5).
/// - v2: + `.hess` frequencies / IR / normal modes + thermo temperature (unit 3.6).
/// - v3: + `_trj.xyz` trajectory + `orca_2json` MO energies/occupancies (unit 3.7).
/// - v4: + relaxed-scan profile (`.relaxscanact/.relaxscanscf.dat`, Phase 4.5 B1).
/// - v5: + Mayer bond orders (`output.out`).
/// - v6: + optimization convergence verdict (`converged: Option<bool>`), read from the
///   output tail BEFORE `.hess` so a non-converged optimization is surfaced honestly and
///   its expected `.hess` geometry mismatch is not a ParseFailed (`wiki/orca/convergence-status.md`).
/// - v7: the convergence verdict is the LAST marker of the whole streamed `output.out` (a 64 KB
///   tail missed the converged marker of a large Opt+Freq, ~164 KB before the end); a SOLVATOR
///   job is routed past the single-structure parse; a single-atom `.hess` (3 zero modes) verifies;
///   + `earlier_not_converged` (an earlier optimization in the same output did not converge) and
///   the NEB `barrier_forward_from_min_eh` / `barrier_reverse_from_min_eh`, all `#[serde(default)]`
///   (rows from v6 and earlier read back `None`).
/// - v8: + `irc` — an IRC job's per-direction convergence verdict ([`IrcSummary`], ADR-029 §2),
///   read in the same streamed pass over `output.out`; `#[serde(default)]` (rows from v7 and earlier
///   read back `None`, which the IRC source refuses as `IrcVerdictMissing`).
/// - v9: + each IRC end's detail (`irc.forward_detail` / `irc.backward_detail`: frames,
///   `E(end) − E(TS)`, gradient — ADR-029 §2a), read from the `IRC PATH SUMMARY` block in the same
///   streamed pass and checked against the trajectories; `#[serde(default)]` (a v8 `irc` reads back
///   with its verdicts and both details `None`). A failed check is a `parse_warnings` entry.
pub const PARSER_VERSION: u32 = 9;

/// The prefix of the `jobs.error_message` a results-parse failure records — written by the
/// poller's post-completion parse (`local_backend::parse_results_after_completion`) and by a
/// re-parse, and matched by the stale-job scan (`commands::reparse`). One spelling, so the scan
/// cannot drift from the writers.
pub(crate) const RESULTS_PARSE_FAILED_PREFIX: &str = "results parse failed: ";

/// The `error_message` line recorded for a results-parse failure `msg` — always ONE line (a line
/// break inside `msg` becomes a space), so the re-parse can retire exactly the line that starts with
/// [`RESULTS_PARSE_FAILED_PREFIX`] and keep the rest of the message (the remote poller's
/// ended-first note) byte for byte.
pub(crate) fn results_parse_failed_message(msg: &str) -> String {
    format!("{RESULTS_PARSE_FAILED_PREFIX}{}", msg.replace(['\r', '\n'], " "))
}

// --------------------------------------------------------------------------- //
// The stored structure (goes into results.data_json verbatim)                   //
// --------------------------------------------------------------------------- //

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtomCharges {
    pub scheme: String, // "mulliken" | "loewdin" | "mayer"
    /// The element order these charges belong to — stored WITH the values so a
    /// future reader can re-check, not trust.
    pub elements: Vec<String>,
    pub atomic_numbers: Vec<u8>,
    pub charges: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FinalGeometry {
    pub elements: Vec<String>,
    pub xyz_angstrom: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GradientJson {
    pub geometry_index: u32,
    /// The `$Geometry(geometry_index)` element order — the bare-positional gradient's
    /// order source, made explicit in storage (not two loose fields).
    pub order_elements: Vec<String>,
    pub grad_eh_per_bohr: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DipoleJson {
    pub magnitude_au: f64,
    pub total_au: [f64; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThermoJson {
    /// Kelvin (measured literal). Needed to derive S from the T·S term.
    pub temperature_k: f64,
    pub el_energy_eh: f64,
    pub zpe_eh: f64,
    pub inner_energy_u_eh: f64,
    pub enthalpy_h_eh: f64,
    /// T·S in Eh, NOT entropy S (measured: == enthalpy_h_eh − free_energy_g_eh).
    pub t_times_s_eh: f64,
    pub free_energy_g_eh: f64,
}

/// Vibrational data from `.hess` (unit 3.6). Stored WITH the `$atoms` element order
/// (the file's order source), per the unit-3.5 rule. Modes are a matrix, not
/// per-atom rows. Frequencies cm⁻¹, IR intensity km/mol (measured); modes are
/// Cartesian (unit-3.6 gate).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrequenciesJson {
    /// `$atoms` element order — the sequence the normal-mode rows (3N Cartesian
    /// coords, atom-major) belong to.
    pub elements: Vec<String>,
    pub frequencies_cm: Vec<f64>,
    /// Negative-frequency count: 0 = minimum, 1 = transition state, >1 = neither.
    pub imaginary_count: usize,
    pub zero_count: usize,
    pub is_linear: bool,
    pub ir_intensity_km_mol: Vec<f64>,
    /// 3N — the normal-mode matrix dimension.
    pub n_modes: usize,
    /// Row-major n×n Cartesian normal modes.
    pub normal_modes: Vec<f64>,
    pub temperature_k: Option<f64>,
    pub scale_factor: Option<f64>,
    /// `.hess` sections with no accessor (rule #10) — surfaced, not dropped.
    pub unknown_sections: Vec<String>,
}

/// Optimization/scan trajectory (unit 3.7). Frames are opt cycles, NOT scan
/// points. Element order stored once (constant across frames — unit-3.5 rule);
/// per-frame Å coords + the comment energy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrajectoryJson {
    pub n_frames: usize,
    pub elements: Vec<String>,
    pub frames: Vec<TrajFrame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrajFrame {
    pub energy_eh: Option<f64>,
    pub xyz_angstrom: Vec<[f64; 3]>,
}

/// Relaxed-surface-scan profile (Phase 4.5 B1) from `.relaxscanact/.relaxscanscf.dat`
/// — **one row per scan point** (NOT the per-cycle trajectory). `act` = composite
/// energy (gCP+D4), `scf` = bare SCF — both kept, never conflated. The coordinate is
/// Å for a `B` (distance) scan, confirmed at read time by the geometry cross-check
/// against each `input.NNN.xyz` (rule #11); degrees for `A`/`D` (cross-check deferred).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanProfileJson {
    /// Scan kind: "B" (distance), "A" (angle), "D" (dihedral).
    pub kind: String,
    /// Scanned atoms, 0-based (the ORCA scan index space).
    pub atoms: Vec<u32>,
    /// "Å" for a distance scan (cross-checked), "°" for angle/dihedral.
    pub coordinate_unit: String,
    pub points: Vec<ScanPointJson>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanPointJson {
    /// Å (B, cross-checked) or degrees (A/D).
    pub coordinate: f64,
    pub energy_act_eh: f64,
    pub energy_scf_eh: f64,
}

/// MO energies + occupancies from `orca_2json` (unit 3.7). `MOCoefficients` are
/// NEVER stored (rule #5). Occupancy is kept so HOMO/LUMO can be re-derived.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrbitalsJson {
    pub energy_unit: String,
    /// `[energy_eh, occupancy]` per MO, ascending energy.
    pub orbitals: Vec<[f64; 2]>,
    pub homo_lumo: Option<HomoLumoJson>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomoLumoJson {
    pub homo_eh: f64,
    pub lumo_eh: f64,
    pub gap_eh: f64,
}

/// One image on a NEB band: arc-length distance (Å) + energy (Eh). In `iterations` the
/// energy is ABSOLUTE (`.NEB.log`); in `mep` it is RELATIVE, image 0 = 0 (`.final.interp`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NebImageJson {
    pub distance_angstrom: f64,
    pub energy_eh: f64,
}

/// One NEB iteration: the discrete band + its barrier + (once climbing) the CI index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NebIterationJson {
    pub index: usize,
    pub images: Vec<NebImageJson>,
    pub barrier_eh: f64,
    pub climbing_image: Option<usize>,
}

/// NEB-TS band results (Stage E3a-1) from `.NEB.log` / `.final.interp` /
/// `_NEB-TS_converged.xyz`, or `None` when the job is not a NEB run (absent-is-normal).
/// The converged TS geometry is exposed so E3a-2 can seed OptTS from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NebResultsJson {
    pub iterations: Vec<NebIterationJson>,
    /// The converged smooth minimum-energy path (relative energies).
    pub mep: Vec<NebImageJson>,
    /// The final iteration's barrier (Eh) as ORCA prints it, measured from **image 0** (the
    /// reactant end of the band).
    pub final_barrier_eh: Option<f64>,
    /// The final iteration's forward barrier (Eh), measured from the **lowest image at or before
    /// the highest one** (a pre-reactive minimum inside the band, else image 0) — see
    /// `parse::neb::barrier_forward_from_min_eh`. `#[serde(default)]`: rows stored before parser
    /// v7 read back `None` (not computed), never a guessed value.
    #[serde(default)]
    pub barrier_forward_from_min_eh: Option<f64>,
    /// The final iteration's reverse barrier (Eh), measured from the **lowest image at or after
    /// the highest one** (the product end, or a post-reactive minimum inside the band).
    /// `#[serde(default)]`, as above.
    #[serde(default)]
    pub barrier_reverse_from_min_eh: Option<f64>,
    /// The converged transition-state geometry (elements + Å).
    pub ts_geometry: FinalGeometry,
    /// The converged TS energy (Eh) from the `_NEB-TS_converged.xyz` comment — the NEB
    /// job's authoritative single energy (`ParsedResults.final_energy_eh` for a NEB job).
    pub ts_energy_eh: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedResults {
    pub parser_version: u32,
    pub final_energy_eh: Option<f64>,
    pub dipole: Option<DipoleJson>,
    pub charges: Vec<AtomCharges>,
    pub thermochemistry: Option<ThermoJson>,
    /// The optimized (last) geometry — the canonical element order for the record.
    pub final_geometry: FinalGeometry,
    pub gradient: Option<GradientJson>,
    /// Vibrational data from `.hess`, or `None` when the job produced none (SP,
    /// GOAT) — a normal state, not an error.
    pub frequencies: Option<FrequenciesJson>,
    /// Optimization/scan trajectory from `_trj.xyz`, or `None` (a single-point job).
    pub trajectory: Option<TrajectoryJson>,
    /// MO energies/occupancies from `orca_2json`, or `None` (xTB/GOAT gbw — normal).
    pub orbitals: Option<OrbitalsJson>,
    /// Relaxed-scan profile from `.relaxscanact/.relaxscanscf.dat`, or `None` when the
    /// job is not a scan (SP/Opt/GOAT — normal, absent-is-not-an-error).
    pub scan: Option<ScanProfileJson>,
    /// NEB-TS band + MEP + converged TS from `.NEB.log`/`.final.interp`/`_NEB-TS_
    /// converged.xyz`, or `None` when the job is not a NEB run (absent-is-normal).
    pub neb: Option<NebResultsJson>,
    /// Mayer bond orders (`output.out`) — the **computed, authoritative** bond order
    /// of the final structure (contrast the editor's geometric estimate). `None` when
    /// the run printed no table (xTB / an SP that didn't print it — absent-is-normal).
    /// `#[serde(default)]` so results rows stored before this field read back as `None`.
    #[serde(default)]
    pub mayer_bond_orders: Option<Vec<crate::parse::mayer::MayerBond>>,
    /// Overall optimization convergence verdict — the LAST marker of the whole streamed
    /// `output.out` ([`OptVerdict`]). `Some(true)` = converged (`*** OPTIMIZATION RUN DONE ***`);
    /// `Some(false)` = reached the max cycle budget without converging (frequencies are
    /// suppressed and the `.hess` geometry mismatch is its expected CONSEQUENCE, not a parse
    /// failure); `None` = no optimization verdict (SP / scan / GOAT — never flagged). Set by
    /// `parse_and_store`; the constructors default it to `None`. `#[serde(default)]` so pre-v6
    /// results rows read back as `None`.
    #[serde(default)]
    pub converged: Option<bool>,
    /// The warning beside [`Self::converged`]: `Some(true)` when the last optimization converged
    /// but an EARLIER one in the same output did not (a multi-step `%compound` / `$new_job`
    /// output — [`VerdictScan::earlier_not_converged`]); `Some(false)` when the single-structure
    /// parse read the output and found none; `None` when it was not checked — no readable
    /// `output.out`, a scan / NEB / 2D-scan result (no single-optimization verdict) or a row
    /// stored before parser v7 (`#[serde(default)]`), never a fabricated `false`.
    #[serde(default)]
    pub earlier_not_converged: Option<bool>,
    /// An IRC job's per-direction verdict (ADR-029 §2): how the `FORWARD IRC` and `BACKWARD IRC`
    /// directions ended, from their headings and banners in the streamed `output.out`. For a v8 parse
    /// of an IRC job (`is_irc`) it is always `Some` — a run with no heading at all is `Absent` /
    /// `Absent`; `None` for a job that is not an IRC, for an IRC job whose `output.out` could not be
    /// read at parse, and for a row stored before parser v8 (`#[serde(default)]`). Never a guessed
    /// verdict: an IRC end is a geometry source only through it (`mcp::resolve`). From v9 it also
    /// carries each end's detail from the `IRC PATH SUMMARY` block (`irc::path_summary`), `None`
    /// per end with a `parse_warnings` entry naming the failed check.
    #[serde(default)]
    pub irc: Option<IrcSummary>,
    /// Blocks ORCA emitted that this reader has no accessor for (rule #10).
    pub unknown_blocks: Vec<String>,
    /// Human-readable warnings for AUXILIARY properties that failed to parse but did NOT
    /// abort the whole results-parse (e.g. Mayer bond orders, orbitals, an IRC end's detail). This is the
    /// honest-or-absent surface (rule #9): when Mayer goes `None` because it FAILED — as
    /// opposed to "was never computed" — the UI shows *why*, rather than silently
    /// dropping it (contrast the orbitals path, which is `eprintln!`-only with no UI
    /// trace). `#[serde(default)]` so results rows stored before this field read back as
    /// empty (same rationale as `unknown_blocks`/`mayer_bond_orders`).
    #[serde(default)]
    pub parse_warnings: Vec<String>,
}

impl ParsedResults {
    fn from_verified(
        v: &Verified,
        hess: Option<&crate::parse::hess::Verified>,
        trajectory: Option<TrajectoryJson>,
        orbitals: Option<OrbitalsJson>,
        scan: Option<ScanProfileJson>,
        neb: Option<NebResultsJson>,
    ) -> Result<ParsedResults, AppError> {
        let geoms = v.geometries()?;
        let last = geoms
            .last()
            .ok_or_else(|| AppError::Internal("verified property.txt has no geometry".into()))?;
        let final_geometry = FinalGeometry {
            elements: last.atoms.iter().map(|a| a.element.clone()).collect(),
            xyz_angstrom: last
                .atoms
                .iter()
                .map(|a| [a.xyz[0].angstrom(), a.xyz[1].angstrom(), a.xyz[2].angstrom()])
                .collect(),
        };

        let ch = v.charges();
        let mut charges = Vec::new();
        for pop in [ch.mulliken, ch.loewdin, ch.mayer].into_iter().flatten() {
            let scheme = match pop.scheme {
                PopulationScheme::Mulliken => "mulliken",
                PopulationScheme::Loewdin => "loewdin",
                PopulationScheme::Mayer => "mayer",
            };
            let elements = pop
                .atomic_numbers
                .iter()
                .map(|&z| symbol_of(z).unwrap_or("?").to_string())
                .collect();
            charges.push(AtomCharges {
                scheme: scheme.to_string(),
                elements,
                atomic_numbers: pop.atomic_numbers,
                charges: pop.charges,
            });
        }

        // Dipole is honest-or-absent (rule #9, `wiki/debugging/024`): absent block →
        // `Ok(None)` → quietly `None` (a dipole-less job stays silent); a present-but-
        // malformed block → `Err` → `None` PLUS a VISIBLE `parse_warnings` entry so the
        // UI shows *why* — never a fabricated `(0,0,0)`. `results` doesn't exist yet, so
        // (as with orbitals below) the warning is buffered here and seeds `parse_warnings`.
        let mut dipole_warnings: Vec<String> = Vec::new();
        let dipole = match v.dipole() {
            Ok(opt) => opt.map(|d| DipoleJson {
                magnitude_au: d.magnitude_au,
                total_au: d.total_au,
            }),
            Err(e) => {
                dipole_warnings.push(format!("Dipole not parsed: {e}"));
                None
            }
        };

        let thermochemistry = v.thermochemistry().map(|t| ThermoJson {
            temperature_k: t.temperature_k,
            el_energy_eh: t.el_energy_eh,
            zpe_eh: t.zpe_eh,
            inner_energy_u_eh: t.inner_energy_u_eh,
            enthalpy_h_eh: t.enthalpy_h_eh,
            t_times_s_eh: t.t_times_s_eh,
            free_energy_g_eh: t.free_energy_g_eh,
        });

        let frequencies = match hess {
            None => None,
            Some(h) => {
                let f = h.frequencies()?;
                let atoms = h.atoms()?;
                let ir: Vec<f64> = h.ir_spectrum()?.iter().map(|r| r.intensity_km_mol).collect();
                let modes = h.normal_modes()?;
                Some(FrequenciesJson {
                    elements: atoms.iter().map(|a| a.element.clone()).collect(),
                    frequencies_cm: f.values_cm,
                    imaginary_count: f.imaginary_count,
                    zero_count: f.zero_count,
                    is_linear: f.is_linear,
                    ir_intensity_km_mol: ir,
                    n_modes: modes.n,
                    normal_modes: modes.into_row_major(),
                    // `$actual_temperature` (measured 0.0) — NOT the calculation
                    // temperature; kept only to surface the raw field. The real
                    // temperature is ThermoJson::temperature_k (from .property.txt).
                    // Never wire this into a temperature display. See hess.rs / parse-sources.md.
                    temperature_k: h.actual_temperature(),
                    // `$frequency_scale_factor` (measured 1.0 = ORCA applied none).
                    // The UI's display scale is a separate, user-owned plot choice.
                    scale_factor: h.frequency_scale_factor(),
                    unknown_sections: h.unknown_section_names(),
                })
            }
        };

        let gradient = v.last_gradient().map(|g| {
            let order_elements = v
                .geometry_for(g.geometry_index)
                .map(|geom| geom.atoms.iter().map(|a| a.element.clone()).collect())
                .unwrap_or_default();
            GradientJson {
                geometry_index: g.geometry_index,
                order_elements,
                grad_eh_per_bohr: g.grad_eh_per_bohr,
            }
        });

        Ok(ParsedResults {
            parser_version: PARSER_VERSION,
            final_energy_eh: v.final_single_point_energy(),
            dipole,
            charges,
            thermochemistry,
            final_geometry,
            gradient,
            frequencies,
            trajectory,
            orbitals,
            scan,
            neb,
            // Populated by the caller (`parse_and_store`) from `output.out`, which this
            // constructor does not have — the single place the atom count is known.
            mayer_bond_orders: None,
            // Likewise the caller sets the convergence verdict from the output tail.
            converged: None,
            earlier_not_converged: None,
            irc: None,
            unknown_blocks: v.unknown_block_names(),
            // Seeded with any dipole warning (an auxiliary reader that failed non-fatally
            // here); the caller (`parse_and_store`) then `append`s orbital warnings and
            // `push`es the Mayer warning — the three coexist, none clobbers another. The
            // essential readers (geometry/energy) already error loudly, not into here.
            parse_warnings: dipole_warnings,
        })
    }

    /// Build a scan job's result from its profile alone (Phase 4.5 B1 fix). A multi-point
    /// scan has no single structure, so the single-structure quantities
    /// (charges/dipole/thermo/gradient/frequencies/orbitals/trajectory) are absent —
    /// leaving them empty is correct, not a gap. Two fields the UI still needs:
    /// - `final_energy_eh` = the profile's LAST point (the composite `act` energy) — the
    ///   value the ResultsCard scan branch already shows; sourced from the profile, NOT
    ///   from the skipped `property.rs`.
    /// - `final_geometry` = that last point's optimized structure (`input.NNN.xyz`), so
    ///   the viewer has a molecule and the scan panel's element cross-check
    ///   (`referenceElements`) has an order. `.xyz` is Å (measured, parse-sources.md);
    ///   the profile's own cross-check already confirmed this scan's coordinate units.
    fn from_scan_profile(dir: &Path, scan: ScanProfileJson) -> Result<ParsedResults, AppError> {
        let final_energy_eh = scan.points.last().map(|p| p.energy_act_eh);
        let n = scan.points.len();
        let final_geometry = if n > 0 {
            let path = dir.join(format!("input.{n:03}.xyz"));
            let (elements, xyz_angstrom) =
                XyzFile::from_path(&path)?.first_frame().ok_or_else(|| {
                    AppError::Internal(format!(
                        "scan final-point geometry ({}) is empty",
                        path.display()
                    ))
                })?;
            FinalGeometry { elements, xyz_angstrom }
        } else {
            FinalGeometry { elements: Vec::new(), xyz_angstrom: Vec::new() }
        };
        Ok(ParsedResults {
            parser_version: PARSER_VERSION,
            final_energy_eh,
            dipole: None,
            charges: Vec::new(),
            thermochemistry: None,
            final_geometry,
            gradient: None,
            frequencies: None,
            trajectory: None,
            orbitals: None,
            scan: Some(scan),
            neb: None,
            mayer_bond_orders: None, // a scan is multi-structure — no single final table
            converged: None,         // a scan has no single-optimization verdict (NotApplicable)
            earlier_not_converged: None,
            irc: None,
            unknown_blocks: Vec::new(),
            parse_warnings: Vec::new(),
        })
    }

    /// Build a **2D** relaxed-scan job's result. A two-coordinate scan's authoritative result
    /// is the SURFACE — served on demand by `read_scan_surface` (unit 4b, a filled contour) —
    /// NOT a 1D profile: the B1 reader correctly **stands down** on the 3-column `.dat`
    /// (`relaxscan.rs` `from_path`), so `scan` is `None` here and NO 2D grid is duplicated into
    /// `results` (it lives in `read_scan_surface`, one source of truth). Every single-structure
    /// quantity is absent — the job's headline energy comes from `job.energy` (set at
    /// completion) and its per-node geometries from the surface's `input.NNN.xyz`. A **clean
    /// `parsed` state, not a failure** (the bug this fixes: the `Ok(None)` stand-down was read as
    /// a ParseFailed). Infallible: it reads nothing. See `wiki/orca/parse-sources.md`.
    fn from_2d_scan() -> ParsedResults {
        ParsedResults {
            parser_version: PARSER_VERSION,
            final_energy_eh: None,
            dipole: None,
            charges: Vec::new(),
            thermochemistry: None,
            final_geometry: FinalGeometry { elements: Vec::new(), xyz_angstrom: Vec::new() },
            gradient: None,
            frequencies: None,
            trajectory: None,
            orbitals: None,
            scan: None, // the surface is served by `read_scan_surface`, never duplicated here
            neb: None,
            mayer_bond_orders: None,
            converged: None,
            earlier_not_converged: None,
            irc: None,
            unknown_blocks: Vec::new(),
            parse_warnings: Vec::new(),
        }
    }

    /// Build a NEB-TS job's result from its BAND (Stage E3a-1 completion). A NEB job is
    /// multi-geometry; its authoritative result is the band + the **converged TS**, which
    /// becomes the job's `final_geometry` (element order == reactant, `neb.rs`-asserted) and
    /// `final_energy_eh` (the converged-TS comment energy). The single-structure quantities
    /// (charges/dipole/thermo/gradient/frequencies/orbitals/trajectory) are absent — a NEB-TS
    /// run has no Freq and no single reference structure; leaving them empty is correct, not
    /// a gap (same discipline as `from_scan_profile`). The band rides in `neb`.
    fn from_neb(neb: NebResultsJson) -> Result<ParsedResults, AppError> {
        Ok(ParsedResults {
            parser_version: PARSER_VERSION,
            final_energy_eh: neb.ts_energy_eh,
            dipole: None,
            charges: Vec::new(),
            thermochemistry: None,
            final_geometry: neb.ts_geometry.clone(),
            gradient: None,
            frequencies: None,
            trajectory: None,
            orbitals: None,
            scan: None,
            neb: Some(neb),
            mayer_bond_orders: None, // a NEB-TS run has no single final Mayer table
            converged: None,         // NEB has its own convergence; no single-opt verdict here
            earlier_not_converged: None,
            irc: None,
            unknown_blocks: Vec::new(),
            parse_warnings: Vec::new(),
        })
    }
}

/// Build the trajectory JSON from a verified `_trj.xyz`. Element order stored once.
fn trajectory_json(xyz: &crate::parse::xyz::Verified) -> TrajectoryJson {
    let frames = xyz.frames();
    let elements = frames
        .first()
        .map(|f| f.atoms.iter().map(|a| a.element.clone()).collect())
        .unwrap_or_default();
    let out_frames = frames
        .iter()
        .map(|f| TrajFrame {
            energy_eh: f.energy_eh,
            xyz_angstrom: f
                .atoms
                .iter()
                .map(|a| [a.xyz[0].angstrom(), a.xyz[1].angstrom(), a.xyz[2].angstrom()])
                .collect(),
        })
        .collect();
    TrajectoryJson { n_frames: frames.len(), elements, frames: out_frames }
}

/// Parse + verify the relaxed-scan profile in `dir`, or `Ok(None)` when the job is
/// not a scan (no `.relaxscanact.dat` — the absent-is-normal pattern, like
/// `orca_json::ensure_gbw_json`). The scanned coordinate spec is parsed from
/// `input_content` here (the reader never reads `input.inp`) and passed into
/// `verify`, whose geometry cross-check confirms the coordinate is Å at read time.
fn relaxscan_profile(
    dir: &Path,
    input_content: &str,
) -> Result<Option<ScanProfileJson>, crate::parse::ParseError> {
    let Some(raw) = RelaxScan::from_path(dir)? else {
        return Ok(None);
    };
    // A present `.relaxscanact.dat` means there WAS a scan; if we cannot read the
    // `%geom Scan` line from the input we cannot run the B geometry cross-check, so
    // fail loudly (rule #9) rather than store an unconfirmed coordinate.
    let spec = parse_scan_spec(input_content).ok_or_else(|| {
        crate::parse::ParseError::Malformed {
            field: "%geom Scan line".into(),
            detail: "a .relaxscanact.dat is present but the input has no parseable Scan line".into(),
        }
    })?;
    let v = raw.verify(&spec)?;
    Ok(Some(ScanProfileJson {
        kind: v.kind().to_string(),
        atoms: v.atoms().to_vec(),
        coordinate_unit: v.coordinate_unit().to_string(),
        points: v
            .points()
            .iter()
            .map(|p| ScanPointJson {
                coordinate: p.coordinate,
                energy_act_eh: p.energy_act_eh,
                energy_scf_eh: p.energy_scf_eh,
            })
            .collect(),
    }))
}

/// Build the MO JSON from a verified `orca_2json`. Coefficients are never included.
fn orbitals_json(mo: &crate::parse::mo::Verified) -> OrbitalsJson {
    let homo_lumo = mo.homo_lumo().map(|(homo, lumo, gap)| HomoLumoJson {
        homo_eh: homo,
        lumo_eh: lumo,
        gap_eh: gap,
    });
    OrbitalsJson {
        energy_unit: mo.energy_unit().unwrap_or("Eh").to_string(),
        orbitals: mo.orbitals().iter().map(|&(e, o)| [e, o]).collect(),
        homo_lumo,
    }
}

// --------------------------------------------------------------------------- //
// The completion hook                                                           //
// --------------------------------------------------------------------------- //

/// What happened when we tried to parse a completed job's results. The caller
/// (LocalBackend) maps these to job status — crucially keeping "the calculation
/// failed" (→ `failed`, decided earlier) distinct from "the calculation
/// succeeded but our parse did not" (→ stays `completed`, error recorded).
#[derive(Debug)]
pub enum ParseOutcome {
    /// Parsed, verified, stored, read back — status should become `parsed`.
    Parsed,
    /// No single-structure artifact to parse — the job stays `completed` (not a
    /// failure). Either `.property.txt` is absent, OR the job is a special type whose
    /// authoritative result is read elsewhere and must NOT be driven to `parsed` by the
    /// single-structure readers: a **GOAT** conformer search (result = the ensemble,
    /// `read_job_ensemble`). (A relaxed scan is the other special type, but it stores a
    /// profile row and returns `Parsed` — see `parse_and_store_scan`.)
    NoArtifact,
    /// The file exists but parsing/verification/storage failed — OUR problem, the
    /// calculation itself is fine. Status stays `completed`; this message is shown.
    ParseFailed(String),
}

/// Parse `input.property.txt` in `job_dir`, verify it against the job's own input
/// geometry, store it, and read it back. The reference geometry is derived here
/// from `input_content` and **passed in** — the artifact reader never reads
/// `input.inp` itself.
pub fn parse_and_store(
    conn: &Connection,
    job_id: &str,
    job_dir: &str,
    input_content: &str,
) -> ParseOutcome {
    let dir = Path::new(job_dir);
    let path = dir.join("input.property.txt");
    if !path.exists() {
        return ParseOutcome::NoArtifact;
    }

    // A relaxed scan is a MULTI-POINT job (Phase 4.5 B1 fix). Its `.property.txt` holds
    // one `$Geometry` per optimization cycle across ALL scan points, so the
    // single-structure authoritative readers do not apply: `property.rs` and the `_trj`
    // `xyz.rs` verify anchor their geometry post-condition on the INPUT (premise: "first
    // structure == input"), but a scan's first `$Geometry` is scan point 1's
    // constrained-optimized geometry, not the input; and `hess.rs`/`mo.rs` anchor on a
    // single FINAL structure, which a multi-point scan does not have. A scan's
    // authoritative result is the PROFILE (B1), whose own per-point geometry cross-check
    // is its live units guard (rule #11). Route a scan there and skip the
    // single-structure readers — detection is the same `.relaxscanact.dat` presence B1
    // already uses. See wiki/debugging/015-scan-property-post-condition.md.
    if dir.join("input.relaxscanact.dat").exists() {
        return parse_and_store_scan(conn, job_id, dir, input_content);
    }

    // A GOAT conformer search is ANOTHER special job type whose authoritative result is
    // the ENSEMBLE (`input.finalensemble.xyz`, read on demand by `read_job_ensemble`),
    // not a single-structure Results dashboard — exactly like a scan's result is the
    // profile. Its `.property.txt`/`_trj.xyz` are the internal optimization CYCLES of one
    // candidate (measured: a butanone GOAT has 17 $Geometry cycles + an 18-frame trj),
    // and its first `$Geometry` ≈ the input, so the single-structure readers would happily
    // parse it and drive the job to `parsed` — surfacing a misleading "17 optimization
    // cycles" trajectory and (via the ensemble panel's terminal-status guard) hiding the
    // conformer ensemble. So route GOAT AWAY from the single-structure parse: do not run
    // the readers, do not store a results row, and leave the job `completed` (NoArtifact →
    // Completed in the caller). The ensemble is read separately. Mirrors the scan branch
    // above and the absent-is-normal discipline. See wiki/debugging/017-goat-parsed-hid-ensemble.md.
    if input_is_goat(input_content) {
        return ParseOutcome::NoArtifact;
    }

    // A SOLVATOR job (`%solvator` block) is routed away exactly like GOAT. ORCA first builds a
    // solvated CLUSTER (solute + NSOLV solvent molecules, `input.solvator.xyz`) and then runs the
    // requested calculation ON THE CLUSTER, so its `.property.txt` holds the cluster (measured:
    // 27 solute + 4 × 12 DMF = 75 atoms, solute rows first), not the input's 27-atom `* xyz`.
    // The single-structure post-condition would rightly refuse it ("expected 27, got 75") and
    // the job would read as a failed parse. What the cluster IS as a result is not decided yet
    // (a later ADR); until then the job stays `completed`, no results row, the cluster stored
    // nowhere. See wiki/orca/solvator.md.
    if input_has_solvator(input_content) {
        return ParseOutcome::NoArtifact;
    }

    // A NEB-TS job is a THIRD special job type — MULTI-geometry, like a scan. Its
    // `.property.txt` holds the BAND (N `$Geometry` blocks), its `.gbw`/`.xyz` the TS, and
    // the input `* xyz` is the REACTANT — so the single-geometry reference model (input ≈
    // property-final, valid for SP/Opt) does not fit: `PropertyFile::verify(&input_ref)`
    // would fire a ~2.45 Å `GeometryMismatch` (a real different-structure, r≈1 — not a unit
    // error, not staleness) and abort before the band reader runs. Route a NEB job to its
    // own band+TS parse and skip the reactant-referenced single-structure post-conditions.
    // See wiki/debugging/020-neb-multigeometry-vs-single-geometry-reference.md.
    if input_has_neb(input_content) {
        return parse_and_store_neb(conn, job_id, dir, input_content);
    }

    // The input's start geometry (with elements) — the reference for `.property.txt`
    // (coords only; it checks element order internally) and for `_trj.xyz` (whose
    // first frame is the start).
    let mut input_ref = match input_reference(input_content) {
        Some(r) if !r.z.is_empty() => r,
        // An unreadable input coordinate block is a LOUD, named parse failure — not a
        // silent skip. The derived identity map (below) is built from this block, so
        // if it cannot be read we cannot verify atom identity at all.
        _ => return ParseOutcome::ParseFailed("no * xyz * block in the job input".into()),
    };

    // The job's IndexMap<OrcaIndex> (unit 1e): a MINTED map from `jobs.index_map_json`
    // (created at create_job from the text↔scene correspondence), or the DERIVED
    // identity map for a legacy/skipped job. `atom_ids` is the INDEPENDENT AtomId
    // anchor the map is cross-checked against inside verify() — scene-sourced when
    // minted (so a corrupted stored map cannot cancel itself out), synthetic 0..n when
    // derived. The map is verified against each artifact, never trusted.
    let (job_map, atom_ids) = match resolve_job_mapping(conn, job_id, &input_ref) {
        Ok(m) => m,
        Err(e) => return ParseOutcome::ParseFailed(e.to_string()),
    };
    input_ref.ids = atom_ids.clone();

    let verified = match PropertyFile::from_path(&path)
        .and_then(|pf| pf.verify(&input_ref, &job_map))
    {
        Ok(v) => v,
        Err(e) => return ParseOutcome::ParseFailed(e.to_string()),
    };

    // Overall optimization convergence verdict (`OptVerdict`): the LAST marker of the whole
    // `output.out`, STREAMED line by line (rule #5 — never loaded whole). Not a tail: the
    // converged marker of a large Opt+Freq precedes the whole frequency section (~164 KB before
    // the end on dexketoprofen), so a 64 KB tail stored `converged = null` for a converged job.
    // An unreadable output is NotApplicable (absent, never a guessed verdict). Read BEFORE
    // `.hess` so a non-converged optimization SHORT-CIRCUITS to an honest verdict: ORCA computes the Freq Hessian at the SEED (`Calc_Hess true`), but a run that
    // exhausted its cycle budget has a FINAL geometry many steps away, so the `.hess`-vs-final
    // geometry check legitimately mismatches — that mismatch is the CONSEQUENCE of
    // non-convergence, not a parse bug. On NotConverged we skip `.hess` (frequencies off a
    // non-stationary point are meaningless) and never surface `.hess: geometry mismatch`; the
    // verdict is stored in `results.converged` so the job never reads as a clean COMPLETED.
    // See wiki/orca/convergence-status.md.
    // The same single pass records whether an EARLIER optimization did not converge although
    // the last one did (`earlier_not_converged`, stored beside the verdict). An unreadable output
    // gives neither: the verdict is NotApplicable and the warning `None` (not checked), never a
    // fabricated "checked, none".
    // The same pass reads an IRC job's per-direction verdict (ADR-029 §2), stored below.
    let scanned: Option<OutputScan> = output_scan_of_file(&dir.join("output.out")).ok();
    let verdict = scanned.map_or(OptVerdict::NotApplicable, |s| s.verdicts.verdict);
    let earlier_not_converged = scanned.map(|s| s.verdicts.earlier_not_converged);
    let not_converged = verdict == OptVerdict::NotConverged;

    // `.hess` is optional: SP/GOAT have none (a normal state). When present, verify
    // it against the OPTIMIZED geometry (the Freq geometry) — the `.property.txt`
    // final `$Geometry`, which we already have — not `input.inp` (the start). Skipped
    // when the optimization did NOT converge: the seed-computed Hessian legitimately
    // mismatches the moved final geometry, and reporting frequencies off a non-stationary
    // point would be dishonest.
    let hess_path = dir.join("input.hess");
    let hess_verified = if hess_path.exists() && !not_converged {
        match final_geometry_reference(&verified, &atom_ids)
            .and_then(|r| Ok(HessFile::from_path(&hess_path)?.verify(&r, &job_map)?))
        {
            Ok(hv) => Some(hv),
            Err(e) => return ParseOutcome::ParseFailed(format!(".hess: {e}")),
        }
    } else {
        None
    };

    // Trajectory (`_trj.xyz`): first frame == the input start geometry. Optional.
    let trj_path = dir.join("input_trj.xyz");
    let trajectory = if trj_path.exists() {
        match XyzFile::from_path(&trj_path).and_then(|x| x.verify(&input_ref, &job_map)) {
            Ok(xv) => Some(trajectory_json(&xv)),
            Err(e) => return ParseOutcome::ParseFailed(format!("_trj.xyz: {e}")),
        }
    } else {
        None
    };

    // Post-condition (rule #9): the optimization-cycle energies have TWO
    // independent sources — the streaming `.out` convergence parser (a regex over
    // a fragile text format) and the `_trj.xyz` frame-comment energies (measured,
    // unit 3.7). Cross-check them so a silent drift in either (e.g. an ORCA 6.2
    // format change that breaks the streaming regex) is a recorded diagnostic, not
    // an invisible wrong/missing energy. This is exactly the check that would have
    // caught defect 2 automatically. Skipped for GOAT: its trajectory is
    // CONFORMERS, not the cycles of one optimization, so the two are unrelated by
    // construction (GOAT has 17 inner-opt blocks vs 18 conformer frames — measured).
    if let Some(traj) = &trajectory {
        if !input_is_goat(input_content) {
            let opt_e = optpoint_energies(&dir.join("output.out"));
            let traj_e: Vec<f64> = traj.frames.iter().filter_map(|f| f.energy_eh).collect();
            if let Err(msg) = cycle_energy_cross_check(&opt_e, &traj_e) {
                return ParseOutcome::ParseFailed(msg);
            }
        }
    }

    // MO energies/occupancies (`orca_2json` over `.gbw`): generated lazily via the
    // user-configured ORCA path (ADR-009); absent for xTB/GOAT gbw (normal). The
    // reference is the optimized (final) geometry — orca_2json's coords are final.
    // An MO-pipeline failure (converter spawn OR the geometry verify) is NON-FATAL:
    // "No MO data is a normal state" (unit 3.7). Energy/geometry/thermo/charges/
    // frequencies still parse and display; only orbitals go absent. So a failure here
    // WARNS and sets `orbitals = None` — it never aborts the whole results parse.
    // Visibility (honest-or-absent, rule #9): like Mayer (below), a *caught Err* here
    // — the converter spawn (`ensure_gbw_json` Err) OR the reader/geometry verify —
    // both `eprintln!`s (console convention: the crate has no `log`/`tracing` dep) AND
    // pushes a VISIBLE `parse_warnings` entry, so the UI shows *why* orbitals are empty:
    // they FAILED, not "weren't computed". The two non-Err absences — `None` (no ORCA
    // path) and `Ok(None)` (no gbw) — are absent-is-normal, NOT errors: no warning.
    // See `wiki/debugging/019` (staleness classifier) and `wiki/modules/parser.md`.
    let mut orbital_warnings: Vec<String> = Vec::new();
    let orbitals = match read_orca_path(conn) {
        None => None,
        Some(orca_path) => match crate::orca_json::ensure_gbw_json(&orca_path, dir) {
            Err(e) => {
                eprintln!("orca_2json (no orbitals): {e}");
                orbital_warnings.push(format!("Orbitals not parsed: {e}"));
                None
            }
            Ok(None) => None,
            Ok(Some(json)) => match final_geometry_reference(&verified, &atom_ids)
                .and_then(|r| Ok(crate::parse::mo::MoJson::from_path(&json)?.verify(&r, &job_map)?))
            {
                Ok(mv) => Some(orbitals_json(&mv)),
                Err(e) => {
                    eprintln!("orca_2json (no orbitals): {e}");
                    orbital_warnings.push(format!("Orbitals not parsed: {e}"));
                    None
                }
            },
        },
    };

    // Relaxed-scan profile (`.relaxscanact/.relaxscanscf.dat`): present only for a
    // scan job, `None` otherwise (absent-is-normal). Its geometry cross-check confirms
    // the coordinate column is Å against each `input.NNN.xyz` (rule #11).
    let scan = match relaxscan_profile(dir, input_content) {
        Ok(s) => s,
        Err(e) => return ParseOutcome::ParseFailed(format!("relaxscan: {e}")),
    };

    // NEB-TS band: on the STANDARD path this is always `None` — a NEB job is detected up
    // front (`input_has_neb`) and routed to `parse_and_store_neb` before this point, so no
    // NEB job reaches here (like a scan branching at `.relaxscanact.dat`). Kept for the
    // absent-is-normal symmetry; the reference is the property-final only because a NEB
    // job never gets this far.
    let neb = match final_geometry_reference(&verified, &atom_ids)
        .and_then(|r| neb_results(dir, input_content, &r))
    {
        Ok(n) => n,
        Err(e) => return ParseOutcome::ParseFailed(format!("neb: {e}")),
    };

    let mut results = match ParsedResults::from_verified(
        &verified,
        hess_verified.as_ref(),
        trajectory,
        orbitals,
        scan,
        neb,
    ) {
        Ok(r) => r,
        Err(e) => return ParseOutcome::ParseFailed(e.to_string()),
    };

    // Surface the convergence verdict on the results (three-state, `wiki/orca/convergence-status.md`):
    // Some(true) converged, Some(false) reached max cycles, None no optimization (SP/scan/GOAT).
    results.converged = verdict.as_flag();
    results.earlier_not_converged = earlier_not_converged;
    // An IRC job's verdict: `Some` whenever the output was read (a run with no heading is Absent /
    // Absent); `None` only when it could not be — never a fabricated verdict.
    // Each end's detail (ADR-029 §2a) comes from the IRC PATH SUMMARY block read in the same pass,
    // checked against both trajectories (read whole, capped, only when the block passed). A failed
    // check — a trajectory read error included — is a `None` detail plus a `parse_warnings` entry,
    // never a failed parse (the Mayer precedent below).
    let mut irc_warnings: Vec<String> = Vec::new();
    if let (true, Some(s)) = (crate::commands::si_export::classify::is_irc(input_content), scanned) {
        use crate::parse::irc::{path_summary, IrcDirection};
        let (b, f) = match s.irc_path {
            Ok(_) => (path_summary::read_trj(dir, IrcDirection::B), path_summary::read_trj(dir, IrcDirection::F)),
            Err(_) => (path_summary::TrjRead::Missing, path_summary::TrjRead::Missing),
        };
        let (irc, warnings) = path_summary::end_details(s.irc, &s.irc_path, &b, &f);
        results.irc = Some(irc);
        irc_warnings = warnings;
    }

    // Drain the orbital-pipeline warnings collected above into the SAME visible sink the
    // Mayer site uses (`results.parse_warnings`). The orbitals are computed before `results`
    // exists (it is assembled from `orbitals`), so the caught-Err warnings are buffered in
    // `orbital_warnings` and folded in here — evaluation order and `None` semantics unchanged.
    results.parse_warnings.append(&mut orbital_warnings);
    results.parse_warnings.append(&mut irc_warnings);

    // Mayer bond orders (`output.out`, streamed — rule #5): the computed authoritative
    // order of the FINAL structure, keyed by the same 0-based atom indices as
    // `final_geometry`. Absent for xTB / an SP that didn't print it (→ `None`, normal).
    // Mayer is an AUXILIARY property — like orbitals, a failure here must NOT hold the
    // essential results (geometry/energy/freq/trajectory, all assembled ABOVE) hostage.
    // So a corrupt/out-of-range table WARNS and sets `None` rather than aborting the whole
    // parse. Unlike orbitals (eprintln!-only, no UI trace), it also pushes a VISIBLE
    // `parse_warnings` entry (honest-or-absent, rule #9): the UI shows *why* Mayer is
    // empty — it FAILED, not "wasn't computed". See `wiki/debugging/023`.
    let natoms = results.final_geometry.elements.len();
    match crate::parse::mayer::read_mayer(&dir.join("output.out"), natoms) {
        Ok(m) => results.mayer_bond_orders = m,
        Err(e) => {
            eprintln!("Mayer bond orders (non-fatal): {e}");
            results.parse_warnings.push(format!("Mayer bond orders not parsed: {e}"));
            results.mayer_bond_orders = None;
        }
    }

    if let Err(e) = store(conn, job_id, &results) {
        return ParseOutcome::ParseFailed(e.to_string());
    }
    // storage post-condition (rule #9): read back and check the per-atom arrays
    // survived serialization with their element order.
    if let Err(e) = verify_stored(conn, job_id, &results) {
        return ParseOutcome::ParseFailed(format!("stored results failed read-back: {e}"));
    }
    ParseOutcome::Parsed
}

/// Parse + store a relaxed-scan job from its PROFILE alone (Phase 4.5 B1 fix). The
/// caller has already confirmed `input.relaxscanact.dat` is present, so this job IS a
/// scan; the single-structure readers' premise ("first structure == input" /
/// "one final structure") is false for it and they are skipped. The profile IS the
/// scan's authoritative result and its per-point geometry cross-check is the scan's
/// units guard (rule #11) — no tolerance is loosened, the guard simply moved to where
/// its premise holds. Three outcomes: a **1D** scan (`Ok(Some)`) → the profile result; a
/// **2D** scan (`Ok(None)` — the B1 reader stood down on the 3-column `.dat`, whose result is
/// the SURFACE via `read_scan_surface`) → a clean `scan: None` result; a genuine reader
/// **error** (`Err`) → a LOUD ParseFailed (rule #9), never a silent skip.
fn parse_and_store_scan(
    conn: &Connection,
    job_id: &str,
    dir: &Path,
    input_content: &str,
) -> ParseOutcome {
    let results = match relaxscan_profile(dir, input_content) {
        // 1D scan: the profile parsed — the existing authoritative-profile result, UNCHANGED.
        Ok(Some(scan)) => match ParsedResults::from_scan_profile(dir, scan) {
            Ok(r) => r,
            Err(e) => return ParseOutcome::ParseFailed(e.to_string()),
        },
        // 2D scan: `.relaxscanact.dat` IS present (we routed here on its presence), but the 1D
        // B1 reader stood down on the 3-column `.dat` (`relaxscan.rs` `from_path` → `Ok(None)`).
        // `Ok(None)` HERE means "2D scan", NOT a failure: its result is the SURFACE, served by
        // `read_scan_surface` (unit 4b). Build a clean 2D-scan result (`scan: None`) and reach
        // `parsed` — never the old "no scan profile parsed" ParseFailed.
        Ok(None) => ParsedResults::from_2d_scan(),
        // A genuine reader ERROR is still a loud ParseFailed (rule #9) — only the present-dat +
        // stood-down (= 2D) case above becomes a clean result; a malformed `.dat` is not swallowed.
        Err(e) => return ParseOutcome::ParseFailed(format!("relaxscan: {e}")),
    };
    if let Err(e) = store(conn, job_id, &results) {
        return ParseOutcome::ParseFailed(e.to_string());
    }
    // storage post-condition (rule #9): read back and check the record survived.
    if let Err(e) = verify_stored(conn, job_id, &results) {
        return ParseOutcome::ParseFailed(format!("stored results failed read-back: {e}"));
    }
    ParseOutcome::Parsed
}

/// Parse + store a NEB-TS job from its BAND + converged TS (Stage E3a-1 completion). The
/// caller confirmed the input carries `NEB-TS`, so this job IS a NEB run: it is
/// MULTI-geometry (band + TS + product) and the single-geometry, input-reactant-referenced
/// post-conditions (`PropertyFile::verify` / `_trj` first-frame / `mo` geom) do NOT apply —
/// they would fail on the reactant≠TS difference (`debugging/020`). The authoritative result
/// is the band (`neb.rs`), and the job's `final_geometry`/energy are the **converged TS**.
/// The reactant `* xyz` supplies ONLY the element ORDER the converged TS is checked against
/// (order preserved, not a geometry match). A present-but-malformed band is LOUD (rule #9).
fn parse_and_store_neb(
    conn: &Connection,
    job_id: &str,
    dir: &Path,
    input_content: &str,
) -> ParseOutcome {
    // Reactant reference from the input `* xyz` — for the TS element-ORDER check only.
    let reactant_ref = match input_reference(input_content) {
        Some(r) if !r.z.is_empty() => r,
        _ => return ParseOutcome::ParseFailed("no * xyz * block in the NEB job input".into()),
    };
    let neb = match neb_results(dir, input_content, &reactant_ref) {
        Ok(Some(n)) => n,
        Ok(None) => {
            return ParseOutcome::ParseFailed(
                "NEB job but no `input.NEB.log` band was parsed".into(),
            )
        }
        Err(e) => return ParseOutcome::ParseFailed(format!("neb: {e}")),
    };
    let results = match ParsedResults::from_neb(neb) {
        Ok(r) => r,
        Err(e) => return ParseOutcome::ParseFailed(e.to_string()),
    };
    if let Err(e) = store(conn, job_id, &results) {
        return ParseOutcome::ParseFailed(e.to_string());
    }
    if let Err(e) = verify_stored(conn, job_id, &results) {
        return ParseOutcome::ParseFailed(format!("stored results failed read-back: {e}"));
    }
    ParseOutcome::Parsed
}

/// Whether a `!` keyword line of the input holds `token` — the one keyword tokenizer of the
/// NEB, GOAT and SI-export predicates: split each `!` line on every non-alphanumeric character
/// and compare whole tokens, ignoring ASCII case (so `NEB-TS` yields `NEB`, and `OptTSx` is not
/// `OptTS`). NOT a fragile regex.
pub(crate) fn bang_lines_have_token(input_content: &str, token: &str) -> bool {
    input_content
        .lines()
        .filter(|l| l.trim_start().starts_with('!'))
        .any(|l| {
            l.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|w| w.eq_ignore_ascii_case(token))
        })
}

/// Whether the input opens a `%name` block (any case), outside a `#` comment. Whole-token: the
/// word after `%` must be exactly `name`, so `%solvatorx` is not `%solvator` and `%mdci` is not
/// `%md`.
pub(crate) fn has_percent_block(input_content: &str, name: &str) -> bool {
    input_content.lines().any(|line| {
        let code = line.split('#').next().unwrap_or("");
        code.split('%').skip(1).any(|after| {
            let word: String = after.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            word.eq_ignore_ascii_case(name)
        })
    })
}

/// Whether a job's input requests a NEB run — a `NEB`/`NEB-TS`/`NEB-CI` token on a `!`
/// keyword line ([`bang_lines_have_token`], the tokenizer [`input_is_goat`] shares).
pub(crate) fn input_has_neb(input_content: &str) -> bool {
    bang_lines_have_token(input_content, "NEB")
}

/// Whether a job's input requests ORCA's SOLVATOR — a `%solvator` block (any case), outside a
/// `#` comment ([`has_percent_block`]). The measured input form is `%SOLVATOR NSOLV 4 END` (job
/// b7bf6c4d).
fn input_has_solvator(input_content: &str) -> bool {
    has_percent_block(input_content, "solvator")
}

/// NEB-TS band results, or `None` when the job is not a NEB run (absent-is-normal). A
/// present `.NEB.log` that does not parse/verify is a LOUD failure (rule #9). The
/// `NImages + 2` image-count post-condition uses `NImages` parsed from THIS job's input
/// (the reader never reads `input.inp`); the converged-TS element order is checked
/// against `reference` — the REACTANT order (the input `* xyz` on the NEB route, or the
/// property-final on the standard path; both equal the reactant order, ORCA preserves it).
fn neb_results(
    dir: &Path,
    input_content: &str,
    reference: &ReferenceGeometry,
) -> Result<Option<NebResultsJson>, AppError> {
    let Some(band) = crate::parse::neb::NebBand::from_path(dir)? else {
        return Ok(None);
    };
    let n_images = parse_nimages(input_content).ok_or_else(|| {
        AppError::Internal("NEB job present but its input has no `NImages`".into())
    })? + 2;
    let v = band.verify(reference, n_images)?;
    let map_images = |imgs: &[crate::parse::neb::BandImage]| -> Vec<NebImageJson> {
        imgs.iter()
            .map(|i| NebImageJson { distance_angstrom: i.distance_angstrom, energy_eh: i.energy_eh })
            .collect()
    };
    let iterations = v
        .iterations()
        .iter()
        .map(|it| NebIterationJson {
            index: it.index,
            images: map_images(&it.images),
            barrier_eh: it.barrier_eh,
            climbing_image: it.climbing_image,
        })
        .collect();
    let (els, xyz) = v.ts_geometry();
    let ts_geometry = FinalGeometry {
        elements: els.to_vec(),
        xyz_angstrom: xyz.to_vec(),
    };
    Ok(Some(NebResultsJson {
        iterations,
        mep: map_images(v.mep()),
        final_barrier_eh: v.final_barrier_eh(),
        barrier_forward_from_min_eh: v.barrier_forward_from_min_eh(),
        barrier_reverse_from_min_eh: v.barrier_reverse_from_min_eh(),
        ts_geometry,
        ts_energy_eh: v.ts_energy_eh(),
    }))
}

/// The `.property.txt` optimized (last) geometry as the reference for the `.hess`/`.mo`
/// geometry post-condition — the Freq/final geometry, not the input geometry. `atom_ids`
/// is the job's AtomId anchor (scene-sourced when minted, synthetic when derived), keyed
/// to the same emit order as the final geometry (== artifact order).

/// `NImages <n>` from a NEB input's `%neb` block (case-insensitive), or `None`.
fn parse_nimages(input_content: &str) -> Option<usize> {
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)NImages\s+(\d+)").unwrap());
    RE.captures(input_content)?.get(1)?.as_str().parse().ok()
}

fn final_geometry_reference(
    v: &Verified,
    atom_ids: &[AtomId],
) -> Result<ReferenceGeometry, AppError> {
    let geoms = v.geometries()?;
    let last = geoms
        .last()
        .ok_or_else(|| AppError::Internal("verified property.txt has no geometry".into()))?;
    let z: Vec<u8> = last.atoms.iter().map(|a| a.z).collect();
    Ok(ReferenceGeometry {
        ids: atom_ids.to_vec(),
        xyz_angstrom: last
            .atoms
            .iter()
            .map(|a| [a.xyz[0].angstrom(), a.xyz[1].angstrom(), a.xyz[2].angstrom()])
            .collect(),
        z,
    })
}

/// What `jobs.index_map_json` holds (unit 1e). Externally tagged, so the on-disk
/// shapes are `{"minted":[<AtomId u32s in text-row order>]}` and
/// `{"skipped":"<reason>"}` — the self-describing skip the parser records instead of a
/// silent NULL.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub enum StoredIndexMap {
    #[serde(rename = "minted")]
    Minted(Vec<u32>),
    #[serde(rename = "skipped")]
    Skipped(String),
}

/// Mint the stored envelope at `create_job` (ADR-016 amendment). ALWAYS returns a
/// value — a minted map or a self-describing skip — so the job is never blocked
/// (input validity is ORCA's business; the map is ours). Reads the **submitted text**
/// and verifies it against the scene; a scene-only mint is refused by construction
/// (`orcastudio_core::mint_index_map`). This is the single mint site — a clone / "new
/// iteration" runs through `create_job` and thus mints its OWN map, never inherited.
pub fn mint_stored_index_map(input_content: &str, scene_json: Option<&str>) -> StoredIndexMap {
    let Some(sj) = scene_json else {
        return StoredIndexMap::Skipped(
            "no scene snapshot on this job (created from raw text) — parse uses the derived identity map"
                .into(),
        );
    };
    match orcastudio_core::scene::deserialize_scene(sj) {
        Err(e) => StoredIndexMap::Skipped(format!(
            "scene snapshot unreadable ({e}) — derived identity map at parse"
        )),
        Ok(scene) => match orcastudio_core::mint_index_map(&scene, input_content) {
            Ok(map) => StoredIndexMap::Minted(map.order().iter().map(|a| a.get()).collect()),
            Err(reason) => StoredIndexMap::Skipped(reason),
        },
    }
}

/// The job's `IndexMap<OrcaIndex>` **and** the AtomId anchor to key references by
/// (unit 1e). Reads `jobs.index_map_json`:
/// - **Minted** + a readable scene → the stored map is used, and the anchor is the
///   scene's `atom_order()` — read from `scene_json`, **independent of the stored
///   map**, so a corrupted stored map is caught by the artifact cross-check in
///   `verify()` rather than cancelling itself out.
/// - **Skipped / NULL / minted-but-scene-gone** → the derived identity map (unit 1d
///   path), anchor `0..n`. The derived path re-verifies against the artifact anyway.
fn resolve_job_mapping(
    conn: &Connection,
    job_id: &str,
    reference: &ReferenceGeometry,
) -> Result<(IndexMap<OrcaIndex>, Vec<AtomId>), AppError> {
    let raw: Option<String> = conn.query_row(
        "SELECT index_map_json FROM jobs WHERE id = ?1",
        [job_id],
        |r| r.get(0),
    )?;
    let derived = || (identity_map_for(reference), derived_identity_ids(reference.z.len()));

    let Some(raw) = raw else { return Ok(derived()) };
    match serde_json::from_str::<StoredIndexMap>(&raw) {
        Ok(StoredIndexMap::Minted(order)) => {
            let scene_json: Option<String> = conn.query_row(
                "SELECT scene_json FROM jobs WHERE id = ?1",
                [job_id],
                |r| r.get(0),
            )?;
            match scene_json.and_then(|s| orcastudio_core::scene::deserialize_scene(&s).ok()) {
                Some(scene) => {
                    let ids: Vec<AtomId> = order.iter().map(|&u| AtomId::new(u)).collect();
                    let map = IndexMap::from_emit_order(&ids);
                    // Anchor from the SCENE, not from the stored map (independence).
                    Ok((map, scene.atom_order()))
                }
                // Minted but the scene snapshot is gone/unreadable — fall back to the
                // derived path (still artifact-verified) rather than trust the map alone.
                None => Ok(derived()),
            }
        }
        // Skipped, or an unparseable envelope — the derived path (1d), artifact-verified.
        Ok(StoredIndexMap::Skipped(_)) | Err(_) => Ok(derived()),
    }
}

/// Idempotent upsert keyed by `job_id`: re-parsing the same job updates the row,
/// never duplicates it.
fn store(conn: &Connection, job_id: &str, r: &ParsedResults) -> Result<(), AppError> {
    let data_json = serde_json::to_string(r)
        .map_err(|e| AppError::Internal(format!("serialize results: {e}")))?;
    let thermo = r.thermochemistry.as_ref();
    // Narrow columns for the card + job-list sorting: imaginary-mode count (the
    // minimum/TS warning) and the HOMO/LUMO gap. NULL when the source is absent.
    let imaginary_count = r.frequencies.as_ref().map(|f| f.imaginary_count as i64);
    let gap_eh = r
        .orbitals
        .as_ref()
        .and_then(|o| o.homo_lumo.as_ref())
        .map(|hl| hl.gap_eh);
    conn.execute(
        "INSERT INTO results (
            job_id, final_energy_eh, dipole_magnitude_au,
            zpe_eh, inner_energy_u_eh, enthalpy_h_eh, t_times_s_eh, free_energy_g_eh,
            imaginary_count, homo_lumo_gap_eh, data_json, parser_version, parsed_at
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12, datetime('now'))
         ON CONFLICT(job_id) DO UPDATE SET
            final_energy_eh=?2, dipole_magnitude_au=?3,
            zpe_eh=?4, inner_energy_u_eh=?5, enthalpy_h_eh=?6, t_times_s_eh=?7, free_energy_g_eh=?8,
            imaginary_count=?9, homo_lumo_gap_eh=?10, data_json=?11, parser_version=?12,
            parsed_at=datetime('now')",
        params![
            job_id,
            r.final_energy_eh,
            r.dipole.as_ref().map(|d| d.magnitude_au),
            thermo.map(|t| t.zpe_eh),
            thermo.map(|t| t.inner_energy_u_eh),
            thermo.map(|t| t.enthalpy_h_eh),
            thermo.map(|t| t.t_times_s_eh),
            thermo.map(|t| t.free_energy_g_eh),
            imaginary_count,
            gap_eh,
            data_json,
            r.parser_version,
        ],
    )?;
    Ok(())
}

/// The authoritative final energy for a job, from the narrow `results` column
/// (populated from `.property.txt`, ADR-012) — `None` if unparsed or absent. Read
/// via the narrow column, not by deserializing the whole `data_json` (unit 3.9
/// defect 2: the header/list energy comes from here, not the output.out tail).
pub fn stored_final_energy(conn: &Connection, job_id: &str) -> Option<f64> {
    conn.query_row(
        "SELECT final_energy_eh FROM results WHERE job_id = ?1",
        params![job_id],
        |r| r.get::<_, Option<f64>>(0),
    )
    .ok()
    .flatten()
}

/// One relaxed-scan point geometry (`input.NNN.xyz`) for the profile viewer
/// (Phase 4.5 B2). Its own element order — the UI cross-checks it against the
/// result geometry before rendering (`elementsAgree`, like the trajectory).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanGeometry {
    pub elements: Vec<String>,
    pub xyz_angstrom: Vec<[f64; 3]>,
}

/// Load the per-point geometries of a relaxed scan — `input.001.xyz … input.00N.xyz`
/// in point order, N taken from the stored [`ScanProfileJson`] (Phase 4.5 B2). Reads
/// each file whole via the `xyz` reader (small, rule #5); **writes nothing to the job
/// dir** (rule #3). `Ok(None)` when the job is not a scan or has no dir yet
/// (absent-is-normal). Re-parses no `.dat` (ADR-012): the profile is already stored;
/// this only fetches the point geometries the chart's click-to-view needs.
pub fn read_scan_geometries(
    conn: &Connection,
    job_id: &str,
    job_dir: Option<&str>,
) -> Result<Option<Vec<ScanGeometry>>, AppError> {
    let Some(results) = read_job_results(conn, job_id)? else {
        return Ok(None);
    };
    let Some(scan) = results.scan else {
        return Ok(None); // not a scan job
    };
    let Some(job_dir) = job_dir else {
        return Ok(None); // no dir → nothing to read
    };
    let dir = Path::new(job_dir);
    let mut out = Vec::with_capacity(scan.points.len());
    for k in 1..=scan.points.len() {
        let path = dir.join(format!("input.{k:03}.xyz"));
        let xyz = XyzFile::from_path(&path)?;
        let (elements, xyz_angstrom) = xyz.first_frame().ok_or_else(|| {
            AppError::Internal(format!("scan point {k} geometry ({}) is empty", path.display()))
        })?;
        out.push(ScanGeometry { elements, xyz_angstrom });
    }
    Ok(Some(out))
}

/// A 2D relaxed-surface scan for the surface viewer (Phase 4.5 Stage 4b): the raw
/// `input.relaxscanact.dat` TEXT (the frontend `parseScanSurface2d` shapes it — the surface is
/// deliberately NOT stored in `results`, ADR-012) plus the per-node point geometries in row order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanSurface2d {
    /// The raw `input.relaxscanact.dat` (space-delimited `c1 c2 E_act` triples).
    pub dat_text: String,
    /// `input.NNN.xyz` for `N = 1..row_count`, in row order — `geometries[NNN - 1]` is the
    /// geometry of `.dat` row `NNN` (= the point-file `NNN`).
    pub geometries: Vec<ScanGeometry>,
}

/// Read a 2D relaxed-surface scan (Stage 4b) — the sibling of [`read_scan_geometries`] for the
/// surface viewer. Returns the `.dat` TEXT + the point geometries in row order.
///
/// **Gated on `input.relaxscanact.dat` EXISTING, NOT on `results.scan`** — a 2D scan legitimately
/// has no `results.scan` (the 1D reader stands down on a 3-column `.dat`, so no results row is
/// stored — measured, `wiki/orca/scan.md`). `Ok(None)` when there is no dir or no `.dat` (a
/// non-scan / not-yet-run job — absent-is-normal, mirroring [`read_scan_geometries`]). Reads each
/// file whole (small, rule #5) with a defensive size cap; **writes nothing** (rule #3).
///
/// **The geometry order is the identity seam:** one geometry per `.dat` data row, `input.NNN.xyz`
/// for `N = 1..row_count`. The frontend derives the grid from `dat_text` and asserts
/// `geometries.len() == N₁ × N₂` before enabling the OptTS handoff, so a partial run (fewer point
/// files than rows) fails the count assert and disables the handoff rather than handing OptTS the
/// wrong node's geometry. Does NOT touch [`read_scan_geometries`] — a file-gated sibling.
pub fn read_scan_surface(job_dir: Option<&str>) -> Result<Option<ScanSurface2d>, AppError> {
    let Some(job_dir) = job_dir else {
        return Ok(None); // no dir → nothing to read
    };
    let dir = Path::new(job_dir);
    let act_path = dir.join("input.relaxscanact.dat");
    if !act_path.exists() {
        return Ok(None); // not a scan (or not run yet) — absent-is-normal
    }
    // Defensive cap: rows (N₁×N₂) × ~40 bytes — KB-scale even for a large grid.
    const MAX_DAT_BYTES: u64 = 8 * 1024 * 1024;
    let meta = std::fs::metadata(&act_path)?;
    if meta.len() > MAX_DAT_BYTES {
        return Err(AppError::Internal(format!(
            "relaxscanact.dat is implausibly large ({} bytes) — refusing to read",
            meta.len()
        )));
    }
    let dat_text = std::fs::read_to_string(&act_path)?;
    // One geometry per NON-EMPTY data row, in order (row NNN ↔ input.NNN.xyz ↔ geometries[NNN-1]).
    let row_count = dat_text.lines().filter(|l| !l.trim().is_empty()).count();
    let mut geometries = Vec::with_capacity(row_count);
    for k in 1..=row_count {
        let path = dir.join(format!("input.{k:03}.xyz"));
        let xyz = XyzFile::from_path(&path)?;
        let (elements, xyz_angstrom) = xyz.first_frame().ok_or_else(|| {
            AppError::Internal(format!("scan point {k} geometry ({}) is empty", path.display()))
        })?;
        geometries.push(ScanGeometry { elements, xyz_angstrom });
    }
    Ok(Some(ScanSurface2d { dat_text, geometries }))
}

/// One converged-MEP band image geometry (`input_MEP_trj.xyz` frame) for the NEB
/// band viewer (N3). Carries its own element order (the UI cross-checks it, like
/// [`ScanGeometry`]) and the frame's `E <Eh>` comment energy. **Distinct from
/// [`NebImageJson`]** — that is a band *point* (distance + energy, no geometry);
/// this is the actual per-image geometry the 3D viewer/stepper renders.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NebImageGeometry {
    /// 0-based MEP index (im0 = reactant end … imN = product end), file order.
    pub index: usize,
    /// The frame's comment energy (Eh), or `None` if the comment carried no number.
    pub energy_eh: Option<f64>,
    pub elements: Vec<String>,
    pub xyz_angstrom: Vec<[f64; 3]>,
}

/// Load the converged NEB MEP band images (`input_MEP_trj.xyz`) in MEP order — the
/// sibling of [`read_scan_geometries`] for the band viewer (N3). Gated on the job
/// being a NEB run (`results.neb` is `Some`); reads the multi-frame `.xyz` whole via
/// the `xyz` reader (small, rule #5) as a **witness** (the band images are display
/// geometries, not the input — no reference post-condition); **writes nothing** to the
/// job dir (rule #3). Re-parses nothing already stored (ADR-012): the band POINTS and
/// the TS geometry are in the stored `NebResultsJson`; this only fetches the per-image
/// geometries the 3D viewer needs. `Ok(None)` — honest absence — when the job is not a
/// NEB run, has no dir yet, **or the MEP file is absent** (never fabricate a band).
pub fn read_neb_geometries(
    conn: &Connection,
    job_id: &str,
    job_dir: Option<&str>,
) -> Result<Option<Vec<NebImageGeometry>>, AppError> {
    let Some(results) = read_job_results(conn, job_id)? else {
        return Ok(None);
    };
    if results.neb.is_none() {
        return Ok(None); // not a NEB job
    }
    let Some(job_dir) = job_dir else {
        return Ok(None); // no dir → nothing to read
    };
    let path = Path::new(job_dir).join("input_MEP_trj.xyz");
    if !path.exists() {
        return Ok(None); // absent MEP file → honest absence, never a fabricated band
    }
    let xyz = XyzFile::from_path(&path)?;
    let out = xyz
        .frames_witness()
        .into_iter()
        .enumerate()
        .map(|(index, (elements, xyz_angstrom, energy_eh))| NebImageGeometry {
            index,
            energy_eh,
            elements,
            xyz_angstrom,
        })
        .collect();
    Ok(Some(out))
}

/// The solvated cluster of a SOLVATOR job, for DISPLAY only (W1-S) — read on demand from the job
/// dir, never stored, never a source for another job (that fork is ADR-029's). `Ok(None)` —
/// absent-is-normal — when the input has no `%solvator` block, the job has no dir yet, or the dir
/// holds neither `input.solvator.xyz` nor `input.property.txt`. Gated on the INPUT (not a results
/// row: a SOLVATOR job is routed to `NoArtifact` and has none). A post-condition failure
/// (`parse::solvator` — solute prefix elements, the Bohr↔Å ratio signature) is a loud `Err`, as is
/// an input without a readable `* xyz` block (the solute reference cannot be built). Reads the
/// small structured files whole under their caps (rule #5); writes nothing (rule #3).
pub fn read_solvator_cluster(
    input_content: &str,
    job_dir: Option<&str>,
) -> Result<Option<crate::parse::solvator::SolvatorCluster>, AppError> {
    use crate::parse::solvator::{find_cluster_file, read_cluster};
    if !input_has_solvator(input_content) {
        return Ok(None);
    }
    let Some(job_dir) = job_dir else {
        return Ok(None);
    };
    let Some((source, path)) = find_cluster_file(Path::new(job_dir)) else {
        return Ok(None);
    };
    let reference = input_reference(input_content)
        .filter(|r| !r.z.is_empty())
        .ok_or_else(|| {
            crate::parse::ParseError::MissingField(
                "the `* xyz` block of the job input (the SOLVATOR solute reference)".into(),
            )
        })?;
    Ok(Some(read_cluster(source, &path, &reference)?))
}

/// Read the stored results for a job (the full JSON structure), or `None`.
pub fn read_job_results(conn: &Connection, job_id: &str) -> Result<Option<ParsedResults>, AppError> {
    let json: Option<String> = conn
        .query_row(
            "SELECT data_json FROM results WHERE job_id = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .ok();
    match json {
        None => Ok(None),
        Some(j) => serde_json::from_str(&j)
            .map(Some)
            .map_err(|e| AppError::Internal(format!("deserialize results: {e}"))),
    }
}

/// Storage-boundary post-condition: what came back must have the same per-atom
/// element order and count as what we wrote. Serialization is a process boundary
/// too (rule #9).
fn verify_stored(conn: &Connection, job_id: &str, expected: &ParsedResults) -> Result<(), AppError> {
    let stored = read_job_results(conn, job_id)?
        .ok_or_else(|| AppError::Internal("results vanished immediately after write".into()))?;
    let n_atoms = stored.final_geometry.elements.len();
    if stored.charges.len() != expected.charges.len() {
        return Err(AppError::Internal("charge scheme count changed on round-trip".into()));
    }
    for (a, b) in expected.charges.iter().zip(&stored.charges) {
        if a.elements != b.elements {
            return Err(AppError::Internal(format!(
                "charge element order changed on round-trip ({} scheme)",
                a.scheme
            )));
        }
        if b.charges.len() != n_atoms {
            return Err(AppError::Internal(format!(
                "{} charges = {} but geometry has {} atoms",
                b.scheme,
                b.charges.len(),
                n_atoms
            )));
        }
    }
    Ok(())
}

/// Energy of every optimization cycle, from the streaming `.out` convergence
/// parser (`convergence.rs`). Reads line-by-line (domain rule #5) — the file is
/// never loaded whole. Empty for a single point (no cycles) or a missing file.
fn optpoint_energies(output_path: &Path) -> Vec<f64> {
    let Ok(file) = File::open(output_path) else {
        return Vec::new();
    };
    let mut parser = ConvergenceParser::new();
    let mut out = Vec::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if let Some(ConvergenceEvent::Opt(p)) = parser.feed(&line) {
            if let Some(e) = p.energy {
                out.push(e);
            }
        }
    }
    out
}

/// Max |ΔE| tolerated between the two cycle-energy sources. They agree
/// bit-for-bit on every real job measured (dexketoprofen, ethane, saddle); the
/// tolerance only guards formatting/rounding, far below any real divergence.
const CYCLE_ENERGY_TOL_EH: f64 = 1e-6;

/// Compare the two independent optimization-cycle energy sequences — the `.out`
/// convergence parser vs the `_trj.xyz` frame energies. `Ok(())` when they agree.
///
/// Measured relationship (dexketoprofen / ethane / saddle): the trajectory may
/// carry ONE extra trailing frame — the converged geometry's final point, which
/// has no optimization-cycle block — so `n_traj ∈ {n_opt, n_opt+1}`, and the
/// shared prefix matches to `CYCLE_ENERGY_TOL_EH`. Either sequence empty →
/// nothing to cross-check (not a plain optimization) → `Ok`. Pure, so it is
/// tested directly.
fn cycle_energy_cross_check(opt_e: &[f64], traj_e: &[f64]) -> Result<(), String> {
    if opt_e.is_empty() || traj_e.is_empty() {
        return Ok(());
    }
    if !(traj_e.len() == opt_e.len() || traj_e.len() == opt_e.len() + 1) {
        return Err(format!(
            "cycle-energy cross-check failed: {} optimization cycles in output.out but {} \
             trajectory frames carry an energy in _trj.xyz (expected equal, or +1 for the \
             converged final frame) — one source is out of step (a parser or ORCA-format drift)",
            opt_e.len(),
            traj_e.len()
        ));
    }
    let k = opt_e.len().min(traj_e.len());
    for i in 0..k {
        let d = (opt_e[i] - traj_e[i]).abs();
        if d > CYCLE_ENERGY_TOL_EH {
            return Err(format!(
                "cycle-energy cross-check failed at cycle {}: output.out has {:.8} Eh but \
                 _trj.xyz has {:.8} Eh (Δ={:.2e} > {:.0e}) — the streaming parser and the \
                 trajectory disagree",
                i + 1,
                opt_e[i],
                traj_e[i],
                d,
                CYCLE_ENERGY_TOL_EH
            ));
        }
    }
    Ok(())
}

/// Is this a GOAT conformer search? Scans `!` keyword lines for the GOAT token
/// (word-boundary, case-insensitive) — the Rust twin of the frontend's
/// `isGoatInput`. A GOAT trajectory is conformers, not one optimization's cycles,
/// so the cycle-energy cross-check does not apply to it.
pub(crate) fn input_is_goat(input_content: &str) -> bool {
    bang_lines_have_token(input_content, "GOAT")
}

/// Extract the `* xyz charge mult … *` block from an ORCA input as the start
/// geometry (elements + Å coords). The reference for `.property.txt` (coords only —
/// it checks element order internally) and for `_trj.xyz` (elements + coords).
pub(crate) fn input_reference(input_content: &str) -> Option<ReferenceGeometry> {
    let (mut z, mut xyz) = (Vec::new(), Vec::new());
    let mut inside = false;
    for line in input_content.lines() {
        let t = line.trim();
        if t.to_lowercase().starts_with("* xyz") {
            inside = true;
            continue;
        }
        if inside {
            if t.starts_with('*') {
                break;
            }
            let toks: Vec<&str> = t.split_whitespace().collect();
            if toks.len() >= 4 {
                if let (Some(zz), Ok(x), Ok(y), Ok(zc)) = (
                    crate::parse::elements::z_of(toks[0]),
                    toks[1].parse(),
                    toks[2].parse(),
                    toks[3].parse(),
                ) {
                    z.push(zz);
                    xyz.push([x, y, zc]);
                }
            }
        }
    }
    if inside {
        // Legacy job (unit 1d): derived identity ids from the coordinate block's atom
        // count — the same 0..n the job map is built from, so the two agree on the
        // green path by construction (unit 1e replaces both with minted ids).
        let ids = derived_identity_ids(z.len());
        Some(ReferenceGeometry { z, xyz_angstrom: xyz, ids })
    } else {
        None
    }
}

/// The user-configured ORCA binary path (rule #7 — a setting, not hard-coded).
fn read_orca_path(conn: &Connection) -> Option<String> {
    conn.query_row(
        "SELECT value FROM settings WHERE key = 'orca_path'",
        [],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTFREQ: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/property_optfreq_ethane.property.txt"
    ));
    const OPTFREQ_INP: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/property_optfreq_ethane.input.inp"
    ));

    fn mem_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        // results.job_id has a FK to jobs(id); give it a parent row to point at.
        conn.execute("CREATE TABLE jobs (id TEXT PRIMARY KEY)", []).unwrap();
        conn.execute("INSERT INTO jobs (id) VALUES ('job1')", []).unwrap();
        crate::db::create_results_table(&conn).unwrap();
        conn
    }

    fn verified() -> Verified {
        let reference = input_reference(OPTFREQ_INP).unwrap();
        let map = identity_map_for(&reference);
        PropertyFile::parse(OPTFREQ).verify(&reference, &map).unwrap()
    }

    // An ethane scene (8 atoms, deliberately non-trivial AtomIds 10..17) whose element
    // order matches the OPTFREQ fixture (C C H H H H H H).
    const ETHANE_SCENE: &str = r#"{"version":2,"fragments":[{"id":"f","name":"ethane","atoms":[
        {"id":10,"element":"C","x":0.0,"y":0.0,"z":0.0},{"id":11,"element":"C","x":0.0,"y":0.0,"z":1.5},
        {"id":12,"element":"H","x":0.0,"y":0.0,"z":0.0},{"id":13,"element":"H","x":0.0,"y":0.0,"z":0.0},
        {"id":14,"element":"H","x":0.0,"y":0.0,"z":0.0},{"id":15,"element":"H","x":0.0,"y":0.0,"z":0.0},
        {"id":16,"element":"H","x":0.0,"y":0.0,"z":0.0},{"id":17,"element":"H","x":0.0,"y":0.0,"z":0.0}
    ],"charge":0,"source":"editor"}],"multiplicity":1,"nextAtomId":18}"#;

    fn jobs_db_with(scene: Option<&str>, index_map_json: Option<&str>) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute(
            "CREATE TABLE jobs (id TEXT PRIMARY KEY, scene_json TEXT, index_map_json TEXT)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO jobs (id, scene_json, index_map_json) VALUES ('job1', ?1, ?2)",
            rusqlite::params![scene, index_map_json],
        )
        .unwrap();
        conn
    }

    #[test]
    fn minted_map_is_load_bearing_permuted_stored_map_is_refused() {
        // Negative control (b): a synthetic job whose stored minted map is PERMUTED
        // (positions 0↔2, a C and an H) makes parse's verify refuse by the artifact
        // cross-check — while the CORRECT minted map verifies. So the stored map is
        // load-bearing, not decorative persistence.
        // Correct: stored order == scene emit order.
        let mut input_ref = input_reference(OPTFREQ_INP).unwrap();
        let conn = jobs_db_with(Some(ETHANE_SCENE), Some(r#"{"minted":[10,11,12,13,14,15,16,17]}"#));
        let (map, ids) = resolve_job_mapping(&conn, "job1", &input_ref).unwrap();
        input_ref.ids = ids;
        assert!(
            PropertyFile::parse(OPTFREQ).verify(&input_ref, &map).is_ok(),
            "the correct minted map verifies"
        );

        // Permuted stored order; the reference ids still come from the SCENE
        // (independent of the stored map), so the permutation cannot cancel out.
        let mut bad_ref = input_reference(OPTFREQ_INP).unwrap();
        let conn2 = jobs_db_with(Some(ETHANE_SCENE), Some(r#"{"minted":[12,11,10,13,14,15,16,17]}"#));
        let (pmap, pids) = resolve_job_mapping(&conn2, "job1", &bad_ref).unwrap();
        bad_ref.ids = pids;
        let err = PropertyFile::parse(OPTFREQ).verify(&bad_ref, &pmap).unwrap_err();
        assert!(matches!(err, crate::parse::ParseError::OrderMismatch { .. }), "{err:?}");
    }

    #[test]
    fn skipped_and_null_fall_back_to_the_derived_identity_map() {
        let reference = input_reference(OPTFREQ_INP).unwrap();
        for stored in [Some(r#"{"skipped":"no scene snapshot"}"#), None] {
            let conn = jobs_db_with(None, stored);
            let (map, ids) = resolve_job_mapping(&conn, "job1", &reference).unwrap();
            // Derived identity: ids are 0..n and the map is the identity.
            assert_eq!(ids, derived_identity_ids(reference.z.len()));
            assert_eq!(map.order(), identity_map_for(&reference).order());
        }
    }

    #[test]
    fn per_atom_charges_carry_their_element_order() {
        let r = ParsedResults::from_verified(&verified(), None, None, None, None, None).unwrap();
        let mulliken = r.charges.iter().find(|c| c.scheme == "mulliken").unwrap();
        assert_eq!(mulliken.elements, ["C", "C", "H", "H", "H", "H", "H", "H"]);
        assert_eq!(mulliken.charges.len(), mulliken.elements.len());
        // JSON keeps them together — this is what a future reader re-checks.
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"elements\""));
        assert!(json.contains("\"charges\""));
    }

    #[test]
    fn store_is_idempotent_on_job_id() {
        let conn = mem_db();
        let r = ParsedResults::from_verified(&verified(), None, None, None, None, None).unwrap();
        store(&conn, "job1", &r).unwrap();
        store(&conn, "job1", &r).unwrap(); // re-parse → update, not duplicate
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM results WHERE job_id='job1'", [], |x| x.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn read_back_preserves_element_order() {
        let conn = mem_db();
        let r = ParsedResults::from_verified(&verified(), None, None, None, None, None).unwrap();
        store(&conn, "job1", &r).unwrap();
        verify_stored(&conn, "job1", &r).expect("round-trip preserves per-atom order");

        let back = read_job_results(&conn, "job1").unwrap().unwrap();
        let m = back.charges.iter().find(|c| c.scheme == "mulliken").unwrap();
        assert_eq!(m.elements, ["C", "C", "H", "H", "H", "H", "H", "H"]);
        assert_eq!(m.charges.len(), 8);
    }

    #[test]
    fn narrow_columns_match_the_json() {
        let conn = mem_db();
        let r = ParsedResults::from_verified(&verified(), None, None, None, None, None).unwrap();
        store(&conn, "job1", &r).unwrap();
        let (energy, ts): (f64, f64) = conn
            .query_row(
                "SELECT final_energy_eh, t_times_s_eh FROM results WHERE job_id='job1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!((energy - r.final_energy_eh.unwrap()).abs() < 1e-12);
        assert!((ts - r.thermochemistry.as_ref().unwrap().t_times_s_eh).abs() < 1e-12);
    }

    #[test]
    fn no_property_file_is_not_a_failure() {
        let conn = mem_db();
        let outcome = parse_and_store(&conn, "job1", "/nonexistent/dir", OPTFREQ_INP);
        assert!(matches!(outcome, ParseOutcome::NoArtifact));
    }

    // --- cycle-energy cross-check (defect 2 post-condition) -----------------

    /// The REAL dexketoprofen (33 atoms, r²SCAN-3c CPCM Opt+Freq) cycle energies:
    /// 16 optimization cycles from output.out, and 17 `_trj.xyz` frames — the 16
    /// plus one trailing converged-geometry frame. Measured (unit 3.9); the two
    /// sources agree bit-for-bit.
    const DEXKET_OPT: [f64; 16] = [
        -843.687198544630, -843.689618984769, -843.689892241908, -843.690114003287,
        -843.690169925981, -843.690267894649, -843.690305293370, -843.690314085785,
        -843.690342684298, -843.690359106485, -843.690377473507, -843.690388695645,
        -843.690386205625, -843.690394448464, -843.690395537446, -843.690395213624,
    ];
    fn dexket_traj() -> Vec<f64> {
        let mut v = DEXKET_OPT.to_vec();
        v.push(-843.690395750533); // the trailing converged frame (+1)
        v
    }

    #[test]
    fn cross_check_matches_on_real_dexketoprofen() {
        // 16 opt cycles vs 17 trajectory frames (the +1 trailing frame) → agree.
        assert!(cycle_energy_cross_check(&DEXKET_OPT, &dexket_traj()).is_ok());
        // Equal counts (no trailing frame) also agree.
        assert!(cycle_energy_cross_check(&DEXKET_OPT, &DEXKET_OPT).is_ok());
    }

    #[test]
    fn cross_check_catches_a_planted_value_divergence() {
        // Perturb one trajectory energy well past the tolerance — the exact class
        // of silent drift (a broken regex, a shifted format) this guards against.
        let mut traj = dexket_traj();
        traj[5] += 0.01;
        let err = cycle_energy_cross_check(&DEXKET_OPT, &traj).unwrap_err();
        assert!(err.contains("cycle 6"), "should name the divergent cycle: {err}");
    }

    #[test]
    fn cross_check_catches_a_count_mismatch() {
        // A trajectory with far more frames than opt cycles (not the +1 case) → err.
        let mut traj = dexket_traj();
        traj.extend([-843.7, -843.7, -843.7]);
        assert!(cycle_energy_cross_check(&DEXKET_OPT, &traj).is_err());
        // Fewer trajectory frames than opt cycles → also a mismatch.
        assert!(cycle_energy_cross_check(&DEXKET_OPT, &DEXKET_OPT[..10]).is_err());
    }

    #[test]
    fn cross_check_skips_when_either_source_is_empty() {
        // SP: no opt cycles; GOAT-skipped: nothing to compare → Ok, never a failure.
        assert!(cycle_energy_cross_check(&[], &dexket_traj()).is_ok());
        assert!(cycle_energy_cross_check(&DEXKET_OPT, &[]).is_ok());
    }

    #[test]
    fn input_is_goat_detects_the_keyword() {
        assert!(input_is_goat("! XTB GOAT\n* xyz 0 1\n*\n"));
        assert!(input_is_goat("! goat tightscf\n")); // case-insensitive
        // A plain optimization is NOT GOAT (the cross-check must run for it).
        assert!(!input_is_goat("! r2SCAN-3c CPCM(ethanol) Opt Freq TightSCF\n"));
        // "GOAT" only as a whole keyword token, not inside another word.
        assert!(!input_is_goat("! SCAPEGOATING\n"));
    }

    /// Defect 2 (unit 3.9) on the REAL 33-atom dexketoprofen job: parse the whole
    /// pipeline and assert (a) the cross-check PASSES on real data (outcome
    /// `Parsed`, so the .out cycle energies and the _trj.xyz frame energies agree),
    /// and (b) `stored_final_energy` — the AUTHORITATIVE value the header/list now
    /// shows — is the real final energy, the one the 64 KB output tail regex could
    /// not reach (164 KB back). Ignored: reads the real ~1.4 MB job dir + spawns
    /// orca_2json.
    #[test]
    #[ignore = "reads the real dexketoprofen job dir from ~/.local/share and runs orca_2json"]
    fn real_dexketoprofen_header_energy_from_results_and_cross_check_passes() {
        let src = format!(
            "{}/.local/share/orcastudio/jobs/b0d1db94-8012-47aa-9d2a-bb5924abca13",
            std::env::var("HOME").unwrap()
        );
        if !Path::new(&src).join("input.property.txt").exists() {
            eprintln!("skipping: real dexketoprofen job dir not present");
            return;
        }
        let tmp = std::env::temp_dir().join(format!("dexket-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for f in ["input.property.txt", "input.inp", "input.hess", "input_trj.xyz", "input.gbw", "output.out"] {
            std::fs::copy(Path::new(&src).join(f), tmp.join(f)).unwrap();
        }
        let input = std::fs::read_to_string(tmp.join("input.inp")).unwrap();

        let conn = Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE jobs (id TEXT PRIMARY KEY)", []).unwrap();
        conn.execute("INSERT INTO jobs (id) VALUES ('dexket')", []).unwrap();
        crate::db::create_results_table(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key,value) VALUES ('orca_path','/opt/orca/orca');",
        )
        .unwrap();

        // The cross-check runs here (33-atom Opt, not GOAT) and must PASS.
        let outcome = parse_and_store(&conn, "dexket", tmp.to_str().unwrap(), &input);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");

        // The authoritative header energy — the value the tail regex missed.
        let e = stored_final_energy(&conn, "dexket").expect("authoritative energy");
        assert!((e - (-843.690395750533)).abs() < 1e-5, "got {e}");
        eprintln!("dexketoprofen authoritative final energy = {e} Eh (tail regex missed it by 164 KB)");
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// Part B gate on the REAL Diels-Alder OptTS job that did NOT converge (reached max
    /// cycles at cycle 50). The seed-computed `.hess` (Calc_Hess true) legitimately
    /// mismatches the moved final geometry — which BEFORE this unit surfaced as
    /// `ParseFailed(".hess: geometry mismatch")` and a misleading COMPLETED. Assert the
    /// honest outcome instead: `Parsed` (results stored), `converged == Some(false)`,
    /// frequencies suppressed — and crucially NOT a `.hess` parse failure. Energy +
    /// geometry are still parsed (the available partial result). Ignored: reads the real
    /// ~2 MB job dir from ~/.local/share.
    #[test]
    #[ignore = "reads the real Diels-Alder OptTS job dir from ~/.local/share"]
    fn real_da_optts_not_converged_is_honest_not_hess_parsefail() {
        let src = format!(
            "{}/.local/share/orcastudio/jobs/e710c8b8-7ab6-4324-af5c-b88d5c1b72eb",
            std::env::var("HOME").unwrap()
        );
        if !Path::new(&src).join("input.property.txt").exists() {
            eprintln!("skipping: real Diels-Alder OptTS job dir not present");
            return;
        }
        let tmp = std::env::temp_dir().join(format!("da-optts-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for f in ["input.property.txt", "input.inp", "input.hess", "input_trj.xyz", "output.out"] {
            std::fs::copy(Path::new(&src).join(f), tmp.join(f)).unwrap();
        }
        let input = std::fs::read_to_string(tmp.join("input.inp")).unwrap();

        let conn = Connection::open_in_memory().unwrap();
        // `index_map_json` NULL → resolve_job_mapping falls back to the DERIVED identity map.
        conn.execute("CREATE TABLE jobs (id TEXT PRIMARY KEY, index_map_json TEXT)", []).unwrap();
        conn.execute("INSERT INTO jobs (id) VALUES ('da')", []).unwrap();
        crate::db::create_results_table(&conn).unwrap();
        // No orca_path → orbitals are skipped (non-fatal), keeping the test off /opt/orca.
        conn.execute("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)", [])
            .unwrap();

        // BEFORE this unit: `ParseFailed(".hess: geometry mismatch")`. Now: an honest `Parsed`.
        let outcome = parse_and_store(&conn, "da", tmp.to_str().unwrap(), &input);
        assert!(
            matches!(outcome, ParseOutcome::Parsed),
            "a non-converged OptTS must parse honestly, not ParseFail on .hess; got {outcome:?}"
        );

        let r = read_job_results(&conn, "da").unwrap().unwrap();
        assert_eq!(r.converged, Some(false), "the non-converged opt must be flagged Some(false)");
        // The verdict itself says "not converged", so there is no separate earlier-step warning.
        assert_eq!(r.earlier_not_converged, Some(false));
        assert!(
            r.frequencies.is_none(),
            "frequencies must be suppressed off a non-stationary point"
        );
        // The available partial result is still there — energy + final geometry parsed.
        assert!(r.final_energy_eh.is_some(), "the last-cycle energy is still reported");
        assert!(!r.final_geometry.elements.is_empty(), "the final geometry is still reported");
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// W1-P A4 end to end (Anton, 2026-12-05): a multi-step output whose earlier optimization
    /// did not converge and whose last one did stores `converged = Some(true)` (the last marker)
    /// AND `earlier_not_converged = Some(true)`; the same job without the earlier failure stores
    /// `Some(false)` — the single-structure parse checked and found none.
    #[test]
    fn a_compound_output_with_an_earlier_failure_stores_the_warning() {
        let fx = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let input = std::fs::read_to_string(fx.join("property_optfreq_ethane.input.inp")).unwrap();
        let done = "                                *** OPTIMIZATION RUN DONE ***\n";
        let failed = "       The optimization did not converge but reached the maximum \n";
        for (tag, output, expected) in [("two", format!("{failed}{done}"), Some(true)), ("one", done.to_string(), Some(false))] {
            let tmp = std::env::temp_dir().join(format!("earlier-nc-{}-{tag}", std::process::id()));
            std::fs::create_dir_all(&tmp).unwrap();
            std::fs::copy(fx.join("property_optfreq_ethane.property.txt"), tmp.join("input.property.txt")).unwrap();
            std::fs::write(tmp.join("output.out"), &output).unwrap();
            let conn = jobs_db_with(None, None);
            crate::db::create_results_table(&conn).unwrap();
            let outcome = parse_and_store(&conn, "job1", tmp.to_str().unwrap(), &input);
            assert!(matches!(outcome, ParseOutcome::Parsed), "{tag}: {outcome:?}");
            let r = read_job_results(&conn, "job1").unwrap().unwrap();
            assert_eq!(r.converged, Some(true), "{tag}: the last marker decides");
            assert_eq!(r.earlier_not_converged, expected, "{tag}");
            std::fs::remove_dir_all(&tmp).ok();
        }
    }

    /// Negative control for the SAME unit: a real CONVERGED Opt+Freq must read
    /// `converged == Some(true)` and STILL parse its `.hess` frequencies — the verdict gate
    /// must not regress a converged job (no spurious "did not converge", no suppressed freqs).
    /// Ignored: reads the real job dir; no orca_2json (orbitals skipped, non-fatal).
    #[test]
    #[ignore = "reads a real converged Opt+Freq job dir from ~/.local/share"]
    fn real_converged_optfreq_is_some_true_with_freqs() {
        let src = format!(
            "{}/.local/share/orcastudio/jobs/d7992449-10e3-47c9-9a16-8e22d60b955d",
            std::env::var("HOME").unwrap()
        );
        if !Path::new(&src).join("input.property.txt").exists() {
            eprintln!("skipping: real converged Opt+Freq job dir not present");
            return;
        }
        let tmp = std::env::temp_dir().join(format!("conv-optfreq-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for f in ["input.property.txt", "input.inp", "input.hess", "input_trj.xyz", "output.out"] {
            std::fs::copy(Path::new(&src).join(f), tmp.join(f)).unwrap();
        }
        let input = std::fs::read_to_string(tmp.join("input.inp")).unwrap();

        let conn = Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE jobs (id TEXT PRIMARY KEY, index_map_json TEXT)", []).unwrap();
        conn.execute("INSERT INTO jobs (id) VALUES ('conv')", []).unwrap();
        crate::db::create_results_table(&conn).unwrap();
        conn.execute("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)", [])
            .unwrap();

        let outcome = parse_and_store(&conn, "conv", tmp.to_str().unwrap(), &input);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");
        let r = read_job_results(&conn, "conv").unwrap().unwrap();
        assert_eq!(r.converged, Some(true), "a converged opt must read Some(true)");
        assert!(r.frequencies.is_some(), "a converged Opt+Freq must still parse its .hess freqs");
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// End-to-end on a COPY of a REAL Opt+Freq job dir: all four readers
    /// (property → hess → trajectory → orca_2json) + store + read-back, on real
    /// files. Copied to a temp dir so orca_2json's `input.json` never pollutes the
    /// user's data. Opt-in like the other real-data tests (needs ORCA at /opt/orca).
    #[test]
    #[ignore = "reads a real job dir from ~/.local/share and runs orca_2json"]
    fn real_optfreq_full_pipeline_end_to_end() {
        let src = format!(
            "{}/.local/share/orcastudio/jobs/d7992449-10e3-47c9-9a16-8e22d60b955d",
            std::env::var("HOME").unwrap()
        );
        if !Path::new(&src).join("input.property.txt").exists() {
            eprintln!("skipping: real job dir not present");
            return;
        }
        // copy the artifacts we read into a scratch dir.
        let tmp = std::env::temp_dir().join(format!("results-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for f in ["input.property.txt", "input.inp", "input.hess", "input_trj.xyz", "input.gbw"] {
            std::fs::copy(Path::new(&src).join(f), tmp.join(f)).unwrap();
        }
        let input = std::fs::read_to_string(tmp.join("input.inp")).unwrap();

        let conn = Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE jobs (id TEXT PRIMARY KEY)", []).unwrap();
        conn.execute("INSERT INTO jobs (id) VALUES ('real1')", []).unwrap();
        crate::db::create_results_table(&conn).unwrap();
        // seed the ORCA path so the orca_2json path runs (rule #7: from settings).
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings (key,value) VALUES ('orca_path','/opt/orca/orca');",
        )
        .unwrap();

        let outcome = parse_and_store(&conn, "real1", tmp.to_str().unwrap(), &input);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");

        let r = read_job_results(&conn, "real1").unwrap().unwrap();
        assert!((r.final_energy_eh.unwrap() - (-79.791851376071)).abs() < 1e-6);
        assert_eq!(r.charges.iter().find(|c| c.scheme == "mulliken").unwrap().charges.len(), 8);
        // .hess: 24 freqs, a minimum.
        let f = r.frequencies.as_ref().expect(".hess frequencies");
        assert_eq!((f.frequencies_cm.len(), f.imaginary_count), (24, 0));
        // _trj.xyz: 5 frames, first carries a comment energy.
        let trj = r.trajectory.as_ref().expect("_trj.xyz trajectory");
        assert_eq!(trj.n_frames, 5);
        assert!(trj.frames[0].energy_eh.is_some());
        // orca_2json: 68 MOs, a HOMO/LUMO gap; NO coefficients in the JSON.
        let orb = r.orbitals.as_ref().expect("orca_2json orbitals");
        assert_eq!(orb.orbitals.len(), 68);
        let gap = orb.homo_lumo.as_ref().expect("HOMO/LUMO").gap_eh;
        assert!(gap > 0.0);
        let stored_json = serde_json::to_string(&r).unwrap();
        assert!(!stored_json.contains("MOCoefficients"), "coefficients must never be stored");
        eprintln!(
            "real Opt+Freq full pipeline: E={:?} Eh, {} freqs, {} frames, gap={:.4} Eh",
            r.final_energy_eh, f.frequencies_cm.len(), trj.n_frames, gap
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    // ── read_scan_geometries (Phase 4.5 B2) — the new command's point loader ──────

    fn scan_fixture_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/scan-ethane-cc")
    }

    fn neb_fixture_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/neb")
    }

    fn ts_pair_distance(g: &FinalGeometry, i: usize, j: usize) -> f64 {
        let a = g.xyz_angstrom[i];
        let b = g.xyz_angstrom[j];
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    #[test]
    fn input_has_neb_detects_the_keyword() {
        assert!(input_has_neb("! r2SCAN-3c NEB-TS SMD(dmf) TightSCF\n* xyz 0 1\n*\n"));
        assert!(input_has_neb("! b3lyp neb-ci\n")); // case-insensitive, any NEB variant
        // A plain optimization / a scan is NOT NEB (the standard path must run for it).
        assert!(!input_has_neb("! r2SCAN-3c Opt Freq TightSCF\n"));
        assert!(!input_has_neb("! r2SCAN-3c LooseOpt\n%geom Scan B 0 1 = 3.0, 1.8, 12 end end\n"));
    }

    #[test]
    fn neb_job_parses_via_the_band_route_not_the_reactant_reference() {
        // The FULL pipeline on the real NEB probe fixtures: a NEB job now PARSES (the E3a-1
        // completion). Before the route it failed at PropertyFile::verify(&input_ref) with a
        // ~2.45 Å GeometryMismatch (reactant ≠ TS) — the bite below proves that pre-state.
        let dir = neb_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let conn = mem_db();

        let outcome = parse_and_store(&conn, "job1", dir.to_str().unwrap(), &input);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");

        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        // The band is the authoritative result: 24 iterations.
        let neb = r.neb.as_ref().expect("NEB band stored");
        assert_eq!(neb.iterations.len(), 24);
        assert_eq!(neb.iterations.last().unwrap().climbing_image, Some(5));
        // final_geometry = the converged TS (N(1)···C(8) ≈ 2.35, the known saddle), NOT the
        // reactant; final_energy = the converged-TS comment energy.
        assert!((ts_pair_distance(&r.final_geometry, 1, 8) - 2.353).abs() < 0.01);
        assert!((r.final_energy_eh.unwrap() - (-472.754853216551)).abs() < 1e-6, "{:?}", r.final_energy_eh);
        // No single-structure quantities mis-attributed from a multi-geometry NEB job.
        assert!(r.charges.is_empty() && r.thermochemistry.is_none());
        assert!(r.frequencies.is_none() && r.trajectory.is_none() && r.scan.is_none());
        // W1-P A5: both barriers measured from the band's minima are stored beside ORCA's
        // image-0 one (forward from image 0 on this band, reverse from the product end).
        assert!((neb.barrier_forward_from_min_eh.unwrap() - 0.01555408).abs() < 1e-8);
        assert!((neb.barrier_reverse_from_min_eh.unwrap() - 0.06764541).abs() < 1e-8);
        // A NEB result has no single-optimization verdict, so the warning is "not checked".
        assert_eq!((r.converged, r.earlier_not_converged), (None, None));
    }

    /// A results row stored before parser v7 has none of the new fields; it reads back with
    /// them ABSENT (`None`), never a fabricated `false` / 0 (`#[serde(default)]`).
    #[test]
    fn a_v6_row_reads_back_with_the_v7_fields_absent() {
        let conn = mem_db();
        let dir = neb_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        assert!(matches!(parse_and_store(&conn, "job1", dir.to_str().unwrap(), &input), ParseOutcome::Parsed));
        // Strip the v7 fields from the stored JSON, as a v6 writer would have stored it.
        let mut v: serde_json::Value = serde_json::from_str(
            &conn.query_row("SELECT data_json FROM results WHERE job_id='job1'", [], |r| r.get::<_, String>(0)).unwrap(),
        )
        .unwrap();
        v.as_object_mut().unwrap().remove("earlier_not_converged");
        let neb = v["neb"].as_object_mut().unwrap();
        neb.remove("barrier_forward_from_min_eh");
        neb.remove("barrier_reverse_from_min_eh");
        conn.execute("UPDATE results SET data_json = ?1 WHERE job_id='job1'", [v.to_string()]).unwrap();
        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        assert_eq!(r.earlier_not_converged, None);
        let neb = r.neb.unwrap();
        assert_eq!((neb.barrier_forward_from_min_eh, neb.barrier_reverse_from_min_eh), (None, None));
        assert!(neb.final_barrier_eh.is_some(), "the old field is untouched");
    }

    #[test]
    fn the_reactant_reference_would_fail_on_a_neb_property_file() {
        // BITE: the OLD single-geometry path — PropertyFile::verify against the input
        // reactant — fails on a NEB job (its property.txt band ≠ the reactant), which is
        // exactly why the NEB route skips it. A large, r≈1 GeometryMismatch (not a unit error).
        let dir = neb_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let reactant_ref = input_reference(&input).unwrap();
        let map = identity_map_for(&reactant_ref);
        let err = PropertyFile::from_path(&dir.join("input.property.txt"))
            .and_then(|pf| pf.verify(&reactant_ref, &map))
            .unwrap_err();
        assert!(
            matches!(err, crate::parse::ParseError::GeometryMismatch { max_delta } if max_delta > 1.0),
            "expected a large GeometryMismatch, got {err:?}"
        );
    }

    /// Only `data_json` is read by `read_job_results`, so a minimal `results` row is
    /// enough to drive `read_scan_geometries` against the real point `.xyz` fixtures.
    fn results_db_with(r: &ParsedResults) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE results (job_id TEXT PRIMARY KEY, data_json TEXT)", [])
            .unwrap();
        conn.execute(
            "INSERT INTO results (job_id, data_json) VALUES ('job1', ?1)",
            params![serde_json::to_string(r).unwrap()],
        )
        .unwrap();
        conn
    }

    fn scan_results(n_points: usize) -> ParsedResults {
        let points = (0..n_points)
            .map(|k| ScanPointJson {
                coordinate: 1.4 + 0.2 * k as f64,
                energy_act_eh: -79.0 - k as f64,
                energy_scf_eh: -79.0 - k as f64 - 0.003,
            })
            .collect();
        let scan = ScanProfileJson {
            kind: "B".into(),
            atoms: vec![0, 1],
            coordinate_unit: "Å".into(),
            points,
        };
        ParsedResults::from_verified(&verified(), None, None, None, Some(scan), None).unwrap()
    }

    #[test]
    fn read_scan_geometries_loads_each_point_file_in_order() {
        let conn = results_db_with(&scan_results(6));
        let dir = scan_fixture_dir();
        let geoms = read_scan_geometries(&conn, "job1", dir.to_str())
            .unwrap()
            .expect("a scan job returns Some(geometries)");
        // one geometry per scan point, in point order.
        assert_eq!(geoms.len(), 6);
        // each carries the ethane element order (its own, UI-checked at the boundary).
        assert_eq!(geoms[0].elements, ["C", "C", "H", "H", "H", "H", "H", "H"]);
        // the scanned C–C distance rises 1.4 → 2.4 Å across the points (the reader read
        // the RIGHT file for each index).
        let cc = |g: &ScanGeometry| {
            let a = g.xyz_angstrom[0];
            let b = g.xyz_angstrom[1];
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        };
        assert!((cc(&geoms[0]) - 1.4).abs() < 1e-3);
        assert!((cc(&geoms[5]) - 2.4).abs() < 1e-3);
    }

    #[test]
    fn read_scan_geometries_is_none_for_a_non_scan_job() {
        // A results row with no scan (scan: None) → Ok(None), absent-is-normal.
        let non_scan =
            ParsedResults::from_verified(&verified(), None, None, None, None, None).unwrap();
        let conn = results_db_with(&non_scan);
        assert!(read_scan_geometries(&conn, "job1", scan_fixture_dir().to_str())
            .unwrap()
            .is_none());
        // …and no dir → None even for a scan job (nothing to read).
        let conn2 = results_db_with(&scan_results(3));
        assert!(read_scan_geometries(&conn2, "job1", None).unwrap().is_none());
    }

    // ── read_scan_surface (Stage 4b) — the 2D surface reader (file-gated sibling) ──

    /// The `.dat` text round-trips AND the point geometries load **in row order**
    /// (`geometries[k-1]` ↔ `input.00k.xyz`) — the identity seam the frontend `nodeRow` map
    /// rides on. Gated on the `.dat` existing (NOT `results.scan`); `None` when absent.
    #[test]
    fn read_scan_surface_loads_dat_and_geometries_in_order() {
        let tmp = std::env::temp_dir().join(format!("scan-surface-2d-{}", std::process::id()));
        std::fs::remove_dir_all(&tmp).ok();
        std::fs::create_dir_all(&tmp).unwrap();
        // A 2×2 grid `.dat` (3 columns `c1 c2 E`), row-major.
        let dat = "  1.0  2.0 -10.0\n  1.0  2.1 -10.1\n  1.1  2.0 -10.2\n  1.1  2.1 -10.3\n";
        std::fs::write(tmp.join("input.relaxscanact.dat"), dat).unwrap();
        // One point geometry per row; the H atom's z encodes the row number so ORDER is checkable.
        for k in 1..=4 {
            std::fs::write(
                tmp.join(format!("input.{k:03}.xyz")),
                format!("2\npoint {k}\nC 0.0 0.0 0.0\nH 0.0 0.0 {k}.0\n"),
            )
            .unwrap();
        }

        let surf = read_scan_surface(tmp.to_str())
            .unwrap()
            .expect("Some for a present .dat");
        assert_eq!(surf.dat_text, dat, "dat_text round-trips verbatim");
        assert_eq!(surf.geometries.len(), 4, "one geometry per non-empty row");
        for k in 1..=4 {
            let hz = surf.geometries[k - 1].xyz_angstrom[1][2];
            assert!(
                (hz - k as f64).abs() < 1e-9,
                "geometries[{}] must be input.{:03}.xyz (row order), got H.z={hz}",
                k - 1,
                k
            );
        }

        // Absent-is-normal: no `.dat` → None (mirrors read_scan_geometries); no dir → None.
        let empty = std::env::temp_dir().join(format!("scan-surface-empty-{}", std::process::id()));
        std::fs::remove_dir_all(&empty).ok();
        std::fs::create_dir_all(&empty).unwrap();
        assert!(read_scan_surface(empty.to_str()).unwrap().is_none());
        assert!(read_scan_surface(None).unwrap().is_none());

        std::fs::remove_dir_all(&tmp).ok();
        std::fs::remove_dir_all(&empty).ok();
    }

    // ── read_neb_geometries (N3) — the band viewer's MEP image loader ─────────────

    fn neb_mep_fixture_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/neb_mep")
    }

    /// A minimal NEB results row — `read_neb_geometries` only gates on `neb` being
    /// `Some`, so the band content is nominal; `ts_energy_eh` = the converged HCN⇌HNC TS.
    fn neb_results() -> ParsedResults {
        let neb = NebResultsJson {
            iterations: Vec::new(),
            mep: Vec::new(),
            final_barrier_eh: None,
            barrier_forward_from_min_eh: None,
            barrier_reverse_from_min_eh: None,
            ts_geometry: FinalGeometry {
                elements: vec!["C".into(), "N".into(), "H".into()],
                xyz_angstrom: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
            },
            ts_energy_eh: Some(-93.324593),
        };
        ParsedResults::from_neb(neb).unwrap()
    }

    #[test]
    fn read_neb_geometries_loads_mep_band_in_order() {
        let conn = results_db_with(&neb_results());
        let dir = neb_mep_fixture_dir();
        let geoms = read_neb_geometries(&conn, "job1", dir.to_str())
            .unwrap()
            .expect("a NEB job returns Some(band geometries)");
        // 10 MEP images (NImages 8 + 2), each the 3-atom HCN⇌HNC frame in [C,N,H] order.
        assert_eq!(geoms.len(), 10);
        for g in &geoms {
            assert_eq!(g.elements, ["C", "N", "H"], "element order preserved per image");
        }
        // `index` mirrors file position (0-based MEP order).
        assert_eq!(geoms[0].index, 0);
        assert_eq!(geoms[9].index, 9);
        // Endpoints carry their OWN comment energies, read in MEP order im0→im9 — a
        // reversed read would swap these.
        assert!((geoms[0].energy_eh.unwrap() - (-93.39966)).abs() < 1e-3, "{:?}", geoms[0].energy_eh);
        assert!((geoms[9].energy_eh.unwrap() - (-93.37583)).abs() < 1e-3, "{:?}", geoms[9].energy_eh);
        // The barrier is in the MIDDLE: the argmax over per-image energy is im4. A
        // reversed or mis-indexed read fails this.
        let argmax = geoms
            .iter()
            .enumerate()
            .max_by(|a, b| {
                a.1.energy_eh.unwrap().partial_cmp(&b.1.energy_eh.unwrap()).unwrap()
            })
            .unwrap()
            .0;
        assert_eq!(argmax, 4, "the saddle image is im4, not an endpoint");
        assert!((geoms[4].energy_eh.unwrap() - (-93.32452)).abs() < 1e-3, "{:?}", geoms[4].energy_eh);
        // …and that max image ≈ the converged TS energy — the saddle lives in the band.
        assert!((geoms[4].energy_eh.unwrap() - (-93.324593)).abs() < 1e-3);
    }

    #[test]
    fn read_neb_geometries_is_none_for_a_non_neb_job() {
        // A results row with no NEB (neb: None) → Ok(None), absent-is-normal (the gate).
        let non_neb =
            ParsedResults::from_verified(&verified(), None, None, None, None, None).unwrap();
        let conn = results_db_with(&non_neb);
        assert!(read_neb_geometries(&conn, "job1", neb_mep_fixture_dir().to_str())
            .unwrap()
            .is_none());
        // …and an absent MEP file → None even for a NEB job (never a fabricated band):
        // a real dir that has no `input_MEP_trj.xyz`.
        let conn2 = results_db_with(&neb_results());
        assert!(read_neb_geometries(&conn2, "job1", std::env::temp_dir().to_str())
            .unwrap()
            .is_none());
    }

    // ── Phase 4.5 B1 fix: scan jobs parse profile-only ───────────────────────────
    // The B2 manual gate caught a real bug: a completed relaxed scan failed the full
    // `parse_and_store`. The single-structure `property.rs` post-condition compared the
    // first `$Geometry` (scan point 1, C–C ≈ 1.400 Å — constrained) against the input
    // (C–C ≈ 1.51–1.53 Å) and failed with `GeometryMismatch` — its premise "first
    // structure == input" is structurally false for a multi-point scan. The fix routes a
    // scan to the profile (B1) and skips the single-structure readers. Root cause + the
    // measured `.property.txt` structure: wiki/debugging/015-scan-property-post-condition.md.

    /// C-scan-full-parse — the full pipeline on the REAL scan fixture dir. **RED before
    /// the fix** (the 0.056-class `GeometryMismatch`), **GREEN after** (profile parsed,
    /// `Parsed`, no error). Closes the test gap: B1 tested `relaxscan` in isolation, never
    /// the full `parse_and_store` on a scan dir. Runs on real artifacts.
    #[test]
    fn scan_job_parses_profile_only_full_pipeline() {
        let dir = scan_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let conn = mem_db();

        let outcome = parse_and_store(&conn, "job1", dir.to_str().unwrap(), &input);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");

        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        // The profile IS the stored authoritative result: 6 points, coordinate in Å.
        let scan = r.scan.as_ref().expect("scan profile stored");
        assert_eq!(scan.points.len(), 6);
        assert_eq!(scan.coordinate_unit, "Å");
        // Header/summary energy sources from the profile's LAST point (act), not property.
        let last_act = scan.points.last().unwrap().energy_act_eh;
        assert!((r.final_energy_eh.unwrap() - last_act).abs() < 1e-12);
        assert!((r.final_energy_eh.unwrap() - (-79.69075938)).abs() < 1e-6, "{:?}", r.final_energy_eh);
        // Final geometry = the last scan point (C–C ≈ 2.4 Å); element order for the panel.
        assert_eq!(r.final_geometry.elements, ["C", "C", "H", "H", "H", "H", "H", "H"]);
        let a = r.final_geometry.xyz_angstrom[0];
        let b = r.final_geometry.xyz_angstrom[1];
        let cc = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
        assert!((cc - 2.4).abs() < 1e-3, "final geometry is the last scan point: {cc}");
        // No single-structure quantities mis-attributed from a multi-point artifact.
        assert!(r.charges.is_empty(), "no per-point charges collapsed into one");
        assert!(r.thermochemistry.is_none() && r.trajectory.is_none() && r.orbitals.is_none());
    }

    /// The RED the fix routes AROUND, demonstrated as a still-biting guard: run the
    /// SINGLE-STRUCTURE `property.rs` post-condition on the scan `.property.txt` against
    /// the scan's own input and confirm it fails loudly. This is *why* a scan is routed
    /// away from it — and proof the tolerance was NOT loosened (the guard still bites
    /// where its premise is asserted). The delta is compression-scale (a real geometry
    /// difference), far below the ≈1.889× a missed Bohr→Å conversion would produce.
    #[test]
    fn single_structure_property_check_bites_on_a_scan_artifact() {
        let dir = scan_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let mut input_ref = input_reference(&input).unwrap();
        let map = identity_map_for(&input_ref);
        input_ref.ids = derived_identity_ids(input_ref.z.len());
        let err = PropertyFile::from_path(&dir.join("input.property.txt"))
            .unwrap()
            .verify(&input_ref, &map)
            .unwrap_err();
        match err {
            crate::parse::ParseError::GeometryMismatch { max_delta } => {
                // C–C compression of scan point 1, not a Bohr blowup (which would be ~1 Å).
                assert!(max_delta > 1e-4, "the guard fires: {max_delta}");
                assert!(max_delta < 0.5, "compression-scale, not a 1.889× Bohr miss: {max_delta}");
            }
            other => panic!("expected GeometryMismatch, got {other:?}"),
        }
    }

    // ── 2D relaxed scan: the B1 stand-down is a CLEAN result, not a ParseFailed ──────────
    const SCAN_2D_DAT: &str =
        include_str!("../tests/fixtures/scan_2d_diels_alder.relaxscanact.dat");

    /// BITE (the gate failure): a REAL 2D relaxed scan (3-column `.relaxscanact.dat` — the
    /// 10×10 Diels-Alder surface) parses to a CLEAN result — `Parsed`, `results.scan` None —
    /// instead of the old `ParseFailed("relaxscan: … no scan profile parsed")`. The surface
    /// itself is served by `read_scan_surface` (unit 4b), never duplicated into `results.scan`.
    #[test]
    fn two_d_scan_parses_not_failed() {
        let tmp = std::env::temp_dir().join(format!("scan-2d-parse-{}", std::process::id()));
        std::fs::remove_dir_all(&tmp).ok();
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("input.relaxscanact.dat"), SCAN_2D_DAT).unwrap();
        let conn = mem_db();
        // input_content is unused on the 2D arm (the B1 reader stands down before reading it).
        let outcome = parse_and_store_scan(&conn, "job1", &tmp, "! XTB Opt\n");
        assert!(matches!(outcome, ParseOutcome::Parsed), "2D scan must parse cleanly: {outcome:?}");
        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        assert!(
            r.scan.is_none(),
            "a 2D scan carries no 1D profile — the surface lives in read_scan_surface"
        );
        assert!(r.final_geometry.elements.is_empty() && r.frequencies.is_none());
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// NEGATIVE control (no 1D regression): a 2-column `.relaxscanact.dat` (the real ethane 1D
    /// scan) still parses its PROFILE — `Parsed`, `results.scan` Some(6 points).
    #[test]
    fn one_d_scan_profile_unchanged() {
        let dir = scan_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let conn = mem_db();
        let outcome = parse_and_store_scan(&conn, "job1", &dir, &input);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");
        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        let scan = r.scan.as_ref().expect("1D scan still stores its profile");
        assert_eq!(scan.points.len(), 6, "the 1D reader + profile are unchanged");
    }

    /// NEGATIVE control (a real failure is not swallowed): a genuinely malformed 2-column
    /// `.relaxscanact.dat` (an `Err` from the reader) is still a ParseFailed — the 2D
    /// clean-result arm must catch only the `Ok(None)` stand-down, never a reader error.
    #[test]
    fn reader_error_is_still_parsefailed() {
        let tmp = std::env::temp_dir().join(format!("scan-2d-bad-{}", std::process::id()));
        std::fs::remove_dir_all(&tmp).ok();
        std::fs::create_dir_all(&tmp).unwrap();
        // A 2-column first row (so the reader does NOT stand down as 2D), but non-numeric →
        // `read_dat` fails → `Err` → ParseFailed.
        std::fs::write(tmp.join("input.relaxscanact.dat"), "foo bar\nbaz qux\n").unwrap();
        let conn = mem_db();
        let outcome = parse_and_store_scan(&conn, "job1", &tmp, "! XTB Opt\n");
        assert!(
            matches!(outcome, ParseOutcome::ParseFailed(_)),
            "a malformed .dat must still ParseFail, not be swallowed as a 2D result: {outcome:?}"
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// C-nonscan-unaffected (routing) — a non-scan dir (no `.relaxscanact.dat`) still
    /// goes through the single-structure `property.rs` reader: the scan branch did not
    /// leak into the Opt/SP/Freq path. (The Bohr guard's *biting* on the non-scan path is
    /// covered where its premise holds — `property::tests::missed_bohr_conversion_fails_loudly`.)
    #[test]
    fn non_scan_dir_still_runs_the_single_structure_readers() {
        let tmp = std::env::temp_dir().join(format!("nonscan-route-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("input.property.txt"), OPTFREQ).unwrap();
        std::fs::write(tmp.join("input.inp"), OPTFREQ_INP).unwrap();
        // No input.relaxscanact.dat → must NOT take the scan branch. The non-scan path
        // resolves the job's IndexMap, so the jobs table needs the full schema.
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();
        let outcome = parse_and_store(&conn, "job1", tmp.to_str().unwrap(), OPTFREQ_INP);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");
        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        assert!(r.scan.is_none(), "a non-scan job has no profile");
        // property.rs actually ran: it produced the per-atom charges a scan does not.
        assert!(!r.charges.is_empty(), "the single-structure property reader ran");
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// C-goat-not-parsed (routing) — a GOAT job dir with a PRESENT `input.property.txt`
    /// (and no scan `.dat`) is routed AWAY from the single-structure readers:
    /// `parse_and_store` returns `NoArtifact`, so the caller leaves the job `completed`
    /// and no results row is stored (its authoritative result is the ensemble, read by
    /// `read_job_ensemble`). The bite: the GOAT input here scans the SAME ethane geometry
    /// as the fixture, so WITHOUT the GOAT branch the single-structure readers parse
    /// `OPTFREQ` and return `Parsed` — the job reaches `parsed` and the ensemble panel's
    /// terminal-status guard hid it (the regression). See debugging/017.
    #[test]
    fn goat_dir_is_routed_past_the_single_structure_readers() {
        let tmp = std::env::temp_dir().join(format!("goat-route-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("input.property.txt"), OPTFREQ).unwrap();
        // A GOAT input over the same ethane geometry as the fixture (body after the ! line).
        let body = OPTFREQ_INP.splitn(2, '\n').nth(1).unwrap();
        let goat_inp = format!("! XTB GOAT\n{body}");
        std::fs::write(tmp.join("input.inp"), &goat_inp).unwrap();
        // Full jobs schema + results table: WITHOUT the GOAT branch this path would derive
        // an identity map, verify OPTFREQ, and return Parsed. No input.relaxscanact.dat, so
        // the scan branch is not taken — the GOAT branch must catch it first.
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();
        let outcome = parse_and_store(&conn, "job1", tmp.to_str().unwrap(), &goat_inp);
        assert!(
            matches!(outcome, ParseOutcome::NoArtifact),
            "GOAT is routed past the single-structure parse (stays completed): {outcome:?}"
        );
        assert!(
            read_job_results(&conn, "job1").unwrap().is_none(),
            "no single-structure results row is stored for a GOAT job"
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    fn solvator_fixture_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/solvator")
    }

    #[test]
    fn input_has_solvator_detects_the_block() {
        // The measured form (job b7bf6c4d) and the lower-case / multi-line spellings.
        assert!(input_has_solvator("! XTB ALPB(DMF)\n%SOLVATOR NSOLV 4 END\n* xyz 0 1\n*\n"));
        assert!(input_has_solvator("! XTB\n%solvator\n  nsolv 4\nend\n"));
        assert!(input_has_solvator("! XTB\n%pal nprocs 4 end %Solvator nsolv 2 end\n"));
        // Not a SOLVATOR job: the word only in a comment, or a different block / word.
        assert!(!input_has_solvator("! XTB ALPB(DMF)\n# try %solvator nsolv 4 end later\n* xyz 0 1\n*\n"));
        assert!(!input_has_solvator("! r2SCAN-3c Opt  # %SOLVATOR next time\n"));
        assert!(!input_has_solvator("! r2SCAN-3c CPCM(DMF) Opt Freq\n%cpcm smd true end\n"));
        assert!(!input_has_solvator("! r2SCAN-3c Opt\n%solvatorx nsolv 4 end\n"));
        assert!(!input_has_solvator("! r2SCAN-3c Opt solvator\n"));
    }

    /// The Rust↔TS parity table: the SAME cases file pins `src/solvator/solvatorCluster.ts`'s
    /// `inputHasSolvator` (W1-S Part B), so the panel gate and this route cannot drift apart.
    #[test]
    fn input_has_solvator_matches_the_shared_parity_table() {
        let text = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/input_has_solvator_cases.json"
        ));
        let cases: Vec<serde_json::Value> = serde_json::from_str(text).unwrap();
        assert!(cases.len() >= 10);
        for c in cases {
            let input = c["input"].as_str().unwrap();
            assert_eq!(input_has_solvator(input), c["expected"].as_bool().unwrap(), "{}", c["why"]);
        }
    }

    /// W1-P A1 — the REAL SOLVATOR job (b7bf6c4d: XTB ALPB(DMF), `%SOLVATOR NSOLV 4 END`, 27-atom
    /// solute): its `.property.txt` holds the 75-atom cluster. It is routed past the
    /// single-structure parse like GOAT: `NoArtifact` (stays `completed`), no results row.
    /// Negative-control target: without the route this returns the 27-vs-75 `ParseFailed`
    /// (asserted directly below on the same files with the `%SOLVATOR` line removed).
    #[test]
    fn solvator_dir_is_routed_past_the_single_structure_readers() {
        let dir = solvator_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();
        let outcome = parse_and_store(&conn, "job1", dir.to_str().unwrap(), &input);
        assert!(
            matches!(outcome, ParseOutcome::NoArtifact),
            "SOLVATOR is routed past the single-structure parse (stays completed): {outcome:?}"
        );
        assert!(read_job_results(&conn, "job1").unwrap().is_none(), "no results row for the cluster");
    }

    /// W1-S — the display read of the cluster: the real SOLVATOR job's dir yields the 75-atom
    /// cluster from its `.property.txt`; gated on the INPUT, absent-is-normal otherwise.
    #[test]
    fn read_solvator_cluster_reads_the_real_cluster_and_is_none_otherwise() {
        use crate::parse::solvator::ClusterSource;
        let dir = solvator_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let c = read_solvator_cluster(&input, dir.to_str()).unwrap().expect("a cluster");
        assert_eq!(c.source, ClusterSource::PropertyTxt);
        assert_eq!((c.solute_atoms, c.solvent_atoms, c.elements.len()), (27, 48, 75));

        // Not a SOLVATOR input (the same files, `%SOLVATOR` line removed) → None, not the cluster.
        let plain: String = input.lines().filter(|l| !l.contains("SOLVATOR")).map(|l| format!("{l}\n")).collect();
        assert!(read_solvator_cluster(&plain, dir.to_str()).unwrap().is_none());
        // No job dir yet → None.
        assert!(read_solvator_cluster(&input, None).unwrap().is_none());
        // A dir with neither file → None.
        let empty = std::env::temp_dir().join(format!("solvator-empty-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        let r = read_solvator_cluster(&input, empty.to_str());
        std::fs::remove_dir_all(&empty).ok();
        assert!(r.unwrap().is_none());
    }

    /// W1-S sweep over every local SOLVATOR job dir (READ-ONLY — `read_solvator_cluster` writes
    /// nothing): each yields its cluster, solute prefix verified, and prints the source, counts and
    /// solute max |Δ|. Ignored: depends on the user's job dirs; skips without a jobs dir, and
    /// fails if the dir holds no SOLVATOR job (it must not pass vacuously).
    #[test]
    #[ignore = "reads the real SOLVATOR job dirs from ~/.local/share (read-only)"]
    fn real_solvator_dirs_all_yield_a_verified_cluster() {
        let jobs = Path::new(&std::env::var("HOME").unwrap()).join(".local/share/orcastudio/jobs");
        let Ok(entries) = std::fs::read_dir(&jobs) else {
            eprintln!("skipping: no jobs dir");
            return;
        };
        let mut seen = 0;
        for e in entries.flatten() {
            let Ok(input) = std::fs::read_to_string(e.path().join("input.inp")) else { continue };
            if !input_has_solvator(&input) {
                continue;
            }
            let c = read_solvator_cluster(&input, e.path().to_str())
                .unwrap_or_else(|err| panic!("{}: {err}", e.path().display()))
                .unwrap_or_else(|| panic!("{}: no cluster file", e.path().display()));
            eprintln!(
                "{} {:?} solute {} solvent {} max|Δ| {:e} Å",
                e.file_name().to_string_lossy(),
                c.source,
                c.solute_atoms,
                c.solvent_atoms,
                c.solute_max_delta_angstrom
            );
            seen += 1;
        }
        eprintln!("{seen} SOLVATOR job dirs read");
        assert!(seen >= 1, "no SOLVATOR job dir found under {}: the sweep would pass vacuously", jobs.display());
    }

    /// A SOLVATOR dir with a cluster file but an input without a readable `* xyz` block is a named
    /// error (no solute reference to check against), never an unchecked cluster.
    #[test]
    fn read_solvator_cluster_without_an_input_solute_is_an_error() {
        let dir = solvator_fixture_dir();
        let err = read_solvator_cluster("! XTB ALPB(DMF)\n%SOLVATOR NSOLV 4 END\n", dir.to_str()).unwrap_err();
        assert!(err.to_string().contains("* xyz"), "{err}");
    }

    /// The pre-state the route fixes, on the same real files: the input WITHOUT its `%SOLVATOR`
    /// line takes the single-structure path and the property post-condition refuses the cluster.
    #[test]
    fn solvator_cluster_without_the_route_is_the_27_vs_75_parse_failure() {
        let dir = solvator_fixture_dir();
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let plain: String = input.lines().filter(|l| !l.contains("SOLVATOR")).map(|l| format!("{l}\n")).collect();
        assert!(!input_has_solvator(&plain));
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();
        match parse_and_store(&conn, "job1", dir.to_str().unwrap(), &plain) {
            ParseOutcome::ParseFailed(msg) => {
                assert!(msg.contains("expected 27") && msg.contains("got 75"), "{msg}")
            }
            other => panic!("expected the 27-vs-75 ParseFailed, got {other:?}"),
        }
    }

    /// W1-P A6 end to end — the REAL single-atom K⁺ Freq job (b432ad63, wB97X-3c CPCM(DMF)):
    /// before A6 its `.hess` failed the zero-mode post-condition ("3 exact-zero (trans/rot)
    /// modes; expected 5 (linear) or 6") and the job read as a failed parse. Now it parses, with
    /// 3 all-zero frequencies (no vibrations — an atom has none).
    #[test]
    fn single_atom_freq_job_parses_end_to_end() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/single_atom_k");
        let input = std::fs::read_to_string(dir.join("input.inp")).unwrap();
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();
        let outcome = parse_and_store(&conn, "job1", dir.to_str().unwrap(), &input);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");
        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        assert_eq!(r.final_geometry.elements, ["K"]);
        let f = r.frequencies.expect("the single-atom .hess is parsed");
        assert_eq!(f.frequencies_cm.len(), 3);
        assert!(f.frequencies_cm.iter().all(|v| *v == 0.0));
        assert_eq!(f.zero_count, 3);
        assert_eq!(r.converged, None, "a Freq-only job has no optimization verdict");
        assert_eq!(r.earlier_not_converged, None, "no output.out in the fixture: not checked");
    }

    /// Mayer is AUXILIARY, not fatal (debugging/023): a job whose Mayer block is corrupt
    /// (here an out-of-range atom index — the reachable loud error) but whose geometry +
    /// energy parse cleanly must still reach `Parsed`. The essential results survive; only
    /// `mayer_bond_orders` goes `None`, AND a VISIBLE `parse_warnings` entry records *why*
    /// (honest-or-absent, rule #9) — it is not silently dropped.
    #[test]
    fn corrupt_mayer_is_non_fatal_and_leaves_a_visible_warning() {
        let tmp = std::env::temp_dir().join(format!("mayer-nonfatal-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("input.property.txt"), OPTFREQ).unwrap();
        std::fs::write(tmp.join("input.inp"), OPTFREQ_INP).unwrap();
        // Ethane has 8 atoms (indices 0..7); index 20 is out of range → read_mayer errors.
        std::fs::write(
            tmp.join("output.out"),
            "Mayer bond orders larger than 0.100000\nB(  0-C , 20-N ) :   0.5\n\n",
        )
        .unwrap();
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();

        let outcome = parse_and_store(&conn, "job1", tmp.to_str().unwrap(), OPTFREQ_INP);
        // The whole parse is NOT held hostage by the auxiliary Mayer failure.
        assert!(matches!(outcome, ParseOutcome::Parsed), "corrupt Mayer must not abort: {outcome:?}");

        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        // Essential results survived.
        assert!(r.final_energy_eh.is_some(), "energy still parsed");
        assert!(!r.final_geometry.elements.is_empty(), "geometry still parsed");
        // Mayer is absent BECAUSE it failed — with a visible reason, not a silent null.
        assert!(r.mayer_bond_orders.is_none(), "the corrupt Mayer table is dropped to None");
        assert!(
            r.parse_warnings.iter().any(|w| w.contains("Mayer bond orders not parsed")),
            "the failure is VISIBLE in parse_warnings, got {:?}",
            r.parse_warnings
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// The positive control for the same seam: a VALID Mayer block (including a
    /// legitimately-NEGATIVE through-space order, the real codeine-cation defect) parses,
    /// is stored EXACTLY, and leaves NO warning. The -0.1016 pair proves negatives are
    /// honest data (debugging/023), not rejected. Ethane has 8 atoms; all indices < 8.
    #[test]
    fn valid_mayer_with_a_negative_order_parses_and_is_stored_exactly() {
        let tmp = std::env::temp_dir().join(format!("mayer-negative-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("input.property.txt"), OPTFREQ).unwrap();
        std::fs::write(tmp.join("input.inp"), OPTFREQ_INP).unwrap();
        std::fs::write(
            tmp.join("output.out"),
            "Mayer bond orders larger than 0.100000\n\
             B(  0-C ,  1-C ) :   1.0100 B(  0-C ,  7-H ) :  -0.1016\n\n",
        )
        .unwrap();
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();

        let outcome = parse_and_store(&conn, "job1", tmp.to_str().unwrap(), OPTFREQ_INP);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");

        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        let bonds = r.mayer_bond_orders.expect("a valid table is stored");
        assert_eq!(bonds.len(), 2);
        let neg = bonds
            .iter()
            .find(|b| (b.i == 0 && b.j == 7) || (b.i == 7 && b.j == 0))
            .expect("the negative through-space pair is kept");
        assert_eq!(neg.order, -0.1016, "the exact negative order round-trips through storage");
        assert!(r.parse_warnings.is_empty(), "a valid table leaves no warning: {:?}", r.parse_warnings);
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// Orbitals are AUXILIARY, exactly like Mayer: a job whose MO pipeline FAILS (here a
    /// malformed, fresh `input.json` that `MoJson::from_path` cannot deserialize — the
    /// `verify` Err arm) but whose geometry + energy parse cleanly must still reach
    /// `Parsed`. The essential results survive; only `orbitals` goes `None`, AND a VISIBLE
    /// `parse_warnings` entry records *why* (honest-or-absent, rule #9) — the same visibility
    /// convention Mayer got in b970a51. This test exercises the SECOND Err arm (the reader/
    /// geometry `verify`), driven via `ensure_gbw_json`'s freshness fast-path so no ORCA
    /// binary is needed: a `.gbw` plus an `input.json` newer than it returns `Ok(Some(json))`,
    /// then the garbage JSON errors in `MoJson::from_path`. The `ensure_gbw_json` Err arm
    /// (converter spawn failure) shares the exact same push, but is not reachable from a unit
    /// test — a non-zero exit / missing output is `Ok(None)`, only a spawn error is `Err`.
    #[test]
    fn failed_orbitals_are_non_fatal_and_leave_a_visible_warning() {
        let tmp = std::env::temp_dir().join(format!("orbitals-nonfatal-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("input.property.txt"), OPTFREQ).unwrap();
        std::fs::write(tmp.join("input.inp"), OPTFREQ_INP).unwrap();
        // A gbw must exist for ensure_gbw_json to look further; contents don't matter here
        // because the fresh input.json below short-circuits generation (is_fresh fast-path:
        // json mtime >= gbw mtime → Ok(Some(json)), no orca_2json spawn). We write the gbw
        // FIRST so input.json is at least as new (is_fresh uses json >= gbw).
        std::fs::write(tmp.join("input.gbw"), b"not a real gbw").unwrap();
        // Malformed JSON: MoJson::from_path -> ParseError::Malformed -> the verify Err arm.
        std::fs::write(tmp.join("input.json"), b"{ this is not valid orca_2json output").unwrap();

        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();
        // read_orca_path must return Some so we reach ensure_gbw_json (the None arm is
        // absent-is-normal and would skip orbitals entirely, warning nothing).
        conn.execute("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)", [])
            .unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('orca_path', '/nonexistent/orca')",
            [],
        )
        .unwrap();

        let outcome = parse_and_store(&conn, "job1", tmp.to_str().unwrap(), OPTFREQ_INP);
        // The whole parse is NOT held hostage by the auxiliary orbitals failure.
        assert!(matches!(outcome, ParseOutcome::Parsed), "failed orbitals must not abort: {outcome:?}");

        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        // Essential results survived and reached storage.
        assert!(r.final_energy_eh.is_some(), "energy still parsed and stored");
        assert!(!r.final_geometry.elements.is_empty(), "geometry still parsed and stored");
        // Orbitals are absent BECAUSE they failed — with a visible reason, not a silent null.
        assert!(r.orbitals.is_none(), "the failed orbital pipeline is dropped to None");
        assert!(
            r.parse_warnings.iter().any(|w| w.contains("Orbitals")),
            "the failure is VISIBLE in parse_warnings and carries the property name, got {:?}",
            r.parse_warnings
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// Splice the OPTFREQ property.txt so `f` mutates ONLY its `$SCF_Dipole_Moment` block
    /// (from the header to the following `$End`, exclusive) — geometry/energy untouched, so
    /// the job still reaches `Parsed`. Used to build the malformed / absent dipole fixtures.
    fn optfreq_with_dipole_block(f: impl Fn(&str) -> String) -> String {
        let src = OPTFREQ;
        let start = src.find("$SCF_Dipole_Moment").expect("OPTFREQ has a dipole block");
        let end_rel = src[start + 1..].find("\n$").expect("a $End follows the block");
        let end = start + 1 + end_rel + 1; // stop at the next `$` (the block's `$End`)
        format!("{}{}{}", &src[..start], f(&src[start..end]), &src[end..])
    }

    /// Dipole is AUXILIARY and honest-or-absent (rule #9, debugging/024): a job whose
    /// `$SCF_Dipole_Moment` block is PRESENT but malformed (here `&dipoleTotal` truncated to
    /// two components) must still reach `Parsed` — essential results survive — while `dipole`
    /// goes `None` (NOT a fabricated `(0,0,0)`) AND a VISIBLE `parse_warnings` entry records
    /// *why*. Same visibility convention Mayer/orbitals got.
    #[test]
    fn malformed_dipole_is_non_fatal_and_leaves_a_visible_warning() {
        let tmp = std::env::temp_dir().join(format!("dipole-nonfatal-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        // Drop the `2  <z>` component row → &dipoleTotal has only two components → malformed.
        let mangled = optfreq_with_dipole_block(|b| {
            b.lines()
                .filter(|l| !l.trim_start().starts_with("2 "))
                .collect::<Vec<_>>()
                .join("\n")
                + "\n"
        });
        std::fs::write(tmp.join("input.property.txt"), &mangled).unwrap();
        std::fs::write(tmp.join("input.inp"), OPTFREQ_INP).unwrap();
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();

        let outcome = parse_and_store(&conn, "job1", tmp.to_str().unwrap(), OPTFREQ_INP);
        assert!(matches!(outcome, ParseOutcome::Parsed), "malformed dipole must not abort: {outcome:?}");

        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        // Essential results survived to storage (Parsed, not ParseFailed).
        assert!(r.final_energy_eh.is_some(), "energy still parsed and stored");
        assert!(!r.final_geometry.elements.is_empty(), "geometry still parsed and stored");
        // Dipole is absent BECAUSE it failed — NOT fabricated as (0,0,0).
        assert!(r.dipole.is_none(), "the malformed dipole is dropped to None, never (0,0,0)");
        assert!(
            r.parse_warnings.iter().any(|w| w.contains("Dipole")),
            "the failure is VISIBLE in parse_warnings and carries the property name, got {:?}",
            r.parse_warnings
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// The regression that pins honest-or-absent's QUIET half: a job whose property.txt has
    /// NO `$SCF_Dipole_Moment` block (26/117 real files) reaches `Parsed`, stores `dipole:
    /// None`, and leaves NO dipole warning. Absent is normal — a naive `Option → Err` would
    /// spew a warning on every legitimately dipole-less job; this test holds that line.
    #[test]
    fn absent_dipole_block_stays_quiet() {
        let tmp = std::env::temp_dir().join(format!("dipole-absent-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        // Remove the whole block (header .. its $End inclusive) → no dipole block at all.
        let src = OPTFREQ;
        let start = src.find("$SCF_Dipole_Moment").unwrap();
        let end_rel = src[start..].find("$End\n").expect("block terminates with $End");
        let end = start + end_rel + "$End\n".len();
        let no_dipole = format!("{}{}", &src[..start], &src[end..]);
        assert!(!no_dipole.contains("$SCF_Dipole_Moment"), "block fully removed");
        std::fs::write(tmp.join("input.property.txt"), &no_dipole).unwrap();
        std::fs::write(tmp.join("input.inp"), OPTFREQ_INP).unwrap();
        let conn = jobs_db_with(None, None);
        crate::db::create_results_table(&conn).unwrap();

        let outcome = parse_and_store(&conn, "job1", tmp.to_str().unwrap(), OPTFREQ_INP);
        assert!(matches!(outcome, ParseOutcome::Parsed), "{outcome:?}");

        let r = read_job_results(&conn, "job1").unwrap().unwrap();
        assert!(r.dipole.is_none(), "absent block → dipole None");
        assert!(
            !r.parse_warnings.iter().any(|w| w.contains("Dipole")),
            "an absent block must NOT warn (absent is normal), got {:?}",
            r.parse_warnings
        );
        std::fs::remove_dir_all(&tmp).ok();
    }
}
