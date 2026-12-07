//! The `get_goat_ensemble` core (ADR-027 W1-M amendment, item 5) on three real GOAT job directories
//! (`tests/fixtures/goat/<id8>/`: `input.inp` and `input.finalensemble.xyz` copied whole; `output.out`
//! is a **trimmed window** — a few lines before the "Final ensemble info" header through "Writing final
//! ensemble" — of the real file, so the fixture stays small):
//! - `c6a2c1b4` `! XTB GOAT`, 7 atoms, 2 members (the `goat.md` example);
//! - `26716472` `! XTB GOAT ALPB(DMF)`, 27 atoms, 108 members (the largest stored ensemble that fits a
//!   fixture; the 240-member one is 960 KB, and the 200-member page is tested on a synthetic ensemble);
//! - `2606c259` `! XTB GOAT ALPB(DMF)`, 5 atoms, 1 member.

use std::io::{BufRead, Read};
use std::path::PathBuf;

use serde_json::Value;

use super::goat::{
    boltzmann_weights, check_against_block, comment_members, delta_e_kcal, goat_ensemble_at, goat_ensemble_view,
    scan_final_ensemble_block, BlockRow, CommentMember, FinalEnsembleBlock, GoatEnsembleView, GoatRefusal,
    PopulationCheck, GAS_CONSTANT_KCAL_MOL_K, GOAT_MEMBERS_MAX, ROOM_TEMPERATURE_K,
};
use super::test_support::{assert_fits, unitless_numeric_keys};
use super::ToolError;
use crate::parse::units::HARTREE_TO_KCAL_MOL;
use crate::parse::xyz::XyzFile;

pub(crate) fn dir(id8: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/goat").join(id8)
}

pub(crate) fn read(id8: &str, file: &str) -> String {
    std::fs::read_to_string(dir(id8).join(file)).unwrap()
}

fn serve(id8: &str, offset: Option<usize>, limit: Option<u32>) -> Result<GoatEnsembleView, ToolError> {
    goat_ensemble_at(id8, &dir(id8), &read(id8, "input.inp"), offset, limit)
}

/// The view from texts, `output` the `output.out` text (`None`: no file).
fn view_of(input: &str, ensemble: &str, output: Option<&str>) -> Result<GoatEnsembleView, ToolError> {
    goat_ensemble_view("j", input, ensemble, output.map(|o| o.as_bytes()), None, None)
}

fn refusal<T: std::fmt::Debug>(r: Result<T, ToolError>) -> String {
    match r {
        Err(ToolError::Refused(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The three real dirs are served, checked against ORCA's own table on the call.
#[test]
fn the_real_ensembles_are_served_and_checked() {
    for (id8, count, level) in
        [("c6a2c1b4", 2, "! XTB GOAT"), ("26716472", 108, "! XTB GOAT ALPB(DMF)"), ("2606c259", 1, "! XTB GOAT ALPB(DMF)")]
    {
        let v = serve(id8, None, None).unwrap_or_else(|e| panic!("{id8}: {e}"));
        assert_eq!((v.member_count, v.members.len(), v.next_offset), (count, count, None), "{id8}");
        assert_eq!(v.method_level, level);
        assert_eq!(v.population_check, PopulationCheck::MatchedOrcaPercentTotal, "{id8}");
        assert_eq!(v.members[0].delta_e_kcal_mol, 0.0);
        assert!(v.members.iter().all(|m| m.converged == Some(true) && m.degeneracy_count == 1));
        let sum: f64 = v.members.iter().map(|m| m.boltzmann_weight_electronic).sum();
        assert!((sum - 1.0).abs() < 1e-12, "{id8}: weights sum to {sum}");
    }
    // goat.md's worked example: (−7.5832080456 − −7.5871830108) × 627.5094740631 = 2.4943 vs ORCA's 2.494.
    let v = serve("c6a2c1b4", None, None).unwrap();
    assert!((v.members[1].delta_e_kcal_mol - 2.4943).abs() < 5e-5, "{}", v.members[1].delta_e_kcal_mol);
    let json = serde_json::to_value(&v).unwrap();
    assert_eq!(
        unitless_numeric_keys(&json, &["boltzmann_weight_electronic", "offset", "limit", "next_offset"]),
        Vec::<String>::new()
    );
}

/// Member `k` is frame `k` of the reader `job:<id>/goat:<k>` resolves through.
#[test]
fn member_k_is_frame_k_of_the_shared_xyz_reader() {
    let text = read("26716472", "input.finalensemble.xyz");
    let frames = XyzFile::parse(&text).unwrap().frames_witness();
    let members = comment_members(&text).unwrap();
    assert_eq!(members.len(), frames.len());
    let lines: Vec<&str> = text.lines().collect();
    let n = 27;
    for (k, m) in members.iter().enumerate() {
        let comment = lines[k * (n + 2) + 1];
        assert_eq!(m.energy_eh, comment.split_whitespace().next().unwrap().parse::<f64>().unwrap(), "member {k}");
    }
}

#[derive(serde::Deserialize)]
struct Golden {
    fixture: String,
    temperature_k: f64,
    energy_eh: Vec<f64>,
    delta_e_kcal_mol: Vec<f64>,
    boltzmann_weight: Vec<f64>,
}

fn golden() -> Golden {
    serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/goat/boltzmann_parity.json"))).unwrap()
}

/// The Rust port equals `deltaEKcal` / `boltzmannWeights` of `ensemble.ts` on the shared golden file
/// (written by the TS functions; `src/scene/ensemble.parity.test.ts` holds the TS side to it).
/// NEGATIVE CONTROL (`ctl:boltzmann_parity`): change `GAS_CONSTANT_KCAL_MOL_K` to 1.987e-3 → red.
#[test]
fn the_weights_equal_the_typescript_functions() {
    let g = golden();
    assert_eq!(g.fixture, "src-tauri/tests/fixtures/goat/26716472/input.finalensemble.xyz");
    let members = comment_members(&read("26716472", "input.finalensemble.xyz")).unwrap();
    let energies: Vec<f64> = members.iter().map(|m| m.energy_eh).collect();
    assert_eq!(energies, g.energy_eh, "the same fixture, the same leading-token energies");
    let close = |a: &[f64], b: &[f64], tag: &str| {
        assert_eq!(a.len(), b.len());
        for (k, (x, y)) in a.iter().zip(b).enumerate() {
            assert!((x - y).abs() <= 1e-12 * y.abs().max(1e-3), "[ctl:boltzmann_parity] {tag}[{k}]: {x} vs {y}");
        }
    };
    close(&delta_e_kcal(&energies), &g.delta_e_kcal_mol, "delta_e");
    close(&boltzmann_weights(&energies, g.temperature_k).unwrap(), &g.boltzmann_weight, "weight");
    assert_eq!(g.temperature_k, ROOM_TEMPERATURE_K);
}

/// The NaN contract and the temperature guard of the TS function, ported.
#[test]
fn a_nan_energy_drops_out_and_a_bad_temperature_is_refused() {
    let w = boltzmann_weights(&[-1.0, f64::NAN, -1.0], ROOM_TEMPERATURE_K).unwrap();
    assert!(w[1].is_nan() && (w[0] - 0.5).abs() < 1e-15 && (w[2] - 0.5).abs() < 1e-15);
    assert!(boltzmann_weights(&[-1.0], 0.0).is_none());
    assert!(delta_e_kcal(&[]).is_empty());
}

/// The constants are the frontend's: the Hartree→kcal factor of `src/units.ts`, R and the room
/// temperature of `src/scene/ensemble.ts`. NEGATIVE CONTROL (`ctl:kcal_parity`): change
/// `HARTREE_TO_KCAL_MOL` to 627.5095 → red.
#[test]
fn the_kcal_factor_equals_the_frontend_constant() {
    let units = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../src/units.ts"));
    let ensemble = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../src/scene/ensemble.ts"));
    let constant = |text: &str, name: &str| -> f64 {
        let re = regex::Regex::new(&format!(r"export const {name} = ([0-9.e-]+);")).unwrap();
        re.captures(text).unwrap_or_else(|| panic!("{name}"))[1].parse().unwrap()
    };
    assert_eq!(HARTREE_TO_KCAL_MOL, constant(units, "HARTREE_TO_KCAL"), "[ctl:kcal_parity]");
    assert_eq!(GAS_CONSTANT_KCAL_MOL_K, constant(ensemble, "GAS_CONSTANT_KCAL"));
    assert_eq!(ROOM_TEMPERATURE_K, constant(ensemble, "ROOM_TEMPERATURE_K"));
}

/// Every comment energy multiplied by 627.5 (a kcal/mol value on the comment line) is refused as a
/// named unit failure. NEGATIVE CONTROL (`ctl:goat_unit`): skip the E₀ and ΔE checks in
/// `check_against_block` → the mis-scaled ensemble is served, red.
#[test]
fn a_mis_scaled_comment_energy_is_a_named_unit_failure() {
    let input = read("26716472", "input.inp");
    let output = read("26716472", "output.out");
    let scaled: String = read("26716472", "input.finalensemble.xyz")
        .lines()
        .map(|l| match l.split_once(" converged=") {
            Some((e, rest)) => format!("{:.10} converged={rest}\n", e.parse::<f64>().unwrap() * HARTREE_TO_KCAL_MOL),
            None => format!("{l}\n"),
        })
        .collect();
    let why = refusal(view_of(&input, &scaled, Some(&output)));
    assert!(why.contains("unit check failed") && why.contains("read as kcal/mol"), "[ctl:goat_unit] {why}");
    // One member's energy off by 0.01 Eh: the ΔE row check refuses (unnamed: no unit ratio).
    let mut lines: Vec<String> = read("26716472", "input.finalensemble.xyz").lines().map(String::from).collect();
    lines[29 + 1] = lines[29 + 1].replacen("-45.50", "-45.51", 1);
    let why = refusal(view_of(&input, &(lines.join("\n") + "\n"), Some(&output)));
    assert!(why.contains("member 1's ΔE"), "{why}");
}

/// Without `output.out`, without the block, or without its terminator the call is refused, never
/// served unchecked.
#[test]
fn no_output_no_block_or_no_terminator_is_refused() {
    let (input, ens, output) = (read("c6a2c1b4", "input.inp"), read("c6a2c1b4", "input.finalensemble.xyz"), read("c6a2c1b4", "output.out"));
    assert!(refusal(view_of(&input, &ens, None)).contains("has no output.out"));
    let no_block = output.replace("Final ensemble info", "Final ensemble");
    assert!(refusal(view_of(&input, &ens, Some(&no_block))).contains("no \"Final ensemble info\" block"));
    let no_end = output.replace("Lowest energy conformer", "Lowest conformer");
    assert!(refusal(view_of(&input, &ens, Some(&no_end))).contains("no `Lowest energy conformer"));
    // A row the regex does not match (a layout change) leaves the row count short: refused.
    let odd_row = output.replacen("2.494", "2.494 kcal", 1);
    assert!(refusal(view_of(&input, &ens, Some(&odd_row))).contains("the table has 1 rows but the ensemble file has 2 members"));
    assert!(refusal(view_of("! B3LYP Opt\n", &ens, Some(&output))).contains("no GOAT keyword"));
    assert!(refusal(view_of(&input, "", Some(&output))).contains("no input.finalensemble.xyz"));
}

/// A comment with no number fails the check (no partial ensemble).
#[test]
fn a_member_without_an_energy_is_refused() {
    let (input, output) = (read("c6a2c1b4", "input.inp"), read("c6a2c1b4", "output.out"));
    let ens = read("c6a2c1b4", "input.finalensemble.xyz").replacen("-7.5832080456", "nan", 1);
    assert!(refusal(view_of(&input, &ens, Some(&output))).contains("member 1 has no finite energy"));
}

/// A reader that fails if read: the block scan must not get here.
struct NoFurther;
impl std::io::Read for NoFurther {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("read past the block"))
    }
}
impl BufRead for NoFurther {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        Err(std::io::Error::other("read past the block"))
    }
    fn consume(&mut self, _: usize) {}
}

/// The scan stops at the block's terminator (rule #5): the rest of the file is never read.
/// NEGATIVE CONTROL (`ctl:goat_stream`): `continue` instead of returning at the terminator → the
/// scan reads on into `NoFurther`, red.
#[test]
fn the_block_scan_stops_at_its_terminator() {
    let output = read("26716472", "output.out");
    let end = output.find("Lowest energy conformer").unwrap();
    let through_terminator = &output[..end + output[end..].find('\n').unwrap() + 1];
    let block = scan_final_ensemble_block(through_terminator.as_bytes().chain(NoFurther))
        .expect("[ctl:goat_stream] the scan returns at the terminator")
        .unwrap();
    assert_eq!(block.rows.len(), 108);
    assert_eq!(block.lowest_energy_eh, -45.504416);
    assert_eq!(block.rows[107], BlockRow { k: 107, delta_e_kcal_mol: 5.879, degeneracy: 1, percent_total: 0.0 });
}

fn block_of(deltas: &[f64], pcts: &[f64], degeneracy: u32, lowest: f64) -> FinalEnsembleBlock {
    FinalEnsembleBlock {
        rows: deltas
            .iter()
            .zip(pcts)
            .enumerate()
            .map(|(k, (d, p))| BlockRow { k, delta_e_kcal_mol: *d, degeneracy, percent_total: *p })
            .collect(),
        lowest_energy_eh: lowest,
    }
}

fn members_of(energies: &[f64]) -> Vec<CommentMember> {
    energies.iter().map(|e| CommentMember { energy_eh: *e, converged: Some(true) }).collect()
}

/// Descending energies, a non-contiguous table, a `% total` off by more than 0.01 pp are refused;
/// a degeneracy above 1 skips the `% total` comparison and says so.
#[test]
fn the_post_conditions_refuse_and_degeneracy_skips() {
    let e = [-10.0, -10.0005];
    let m = members_of(&e);
    let w = boltzmann_weights(&e, ROOM_TEMPERATURE_K).unwrap();
    let d = delta_e_kcal(&e);
    let p: Vec<f64> = w.iter().map(|x| (x * 1e4).round() / 1e2).collect();
    assert!(matches!(
        check_against_block(&m, &block_of(&d, &p, 1, -10.0), &w),
        Err(GoatRefusal::NotAscending { prev: 0, k: 1, .. })
    ));
    let e = [-10.0, -9.999];
    let (m, w, d) = (members_of(&e), boltzmann_weights(&e, ROOM_TEMPERATURE_K).unwrap(), delta_e_kcal(&e));
    let p: Vec<f64> = w.iter().map(|x| (x * 1e4).round() / 1e2).collect();
    assert_eq!(check_against_block(&m, &block_of(&d, &p, 1, -10.0), &w), Ok(PopulationCheck::MatchedOrcaPercentTotal));
    let mut off = p.clone();
    off[1] += 0.05;
    assert!(matches!(check_against_block(&m, &block_of(&d, &off, 1, -10.0), &w), Err(GoatRefusal::Population { k: 1, .. })));
    assert_eq!(check_against_block(&m, &block_of(&d, &off, 2, -10.0), &w), Ok(PopulationCheck::SkippedDegeneracyAboveOne));
    let mut gap = block_of(&d, &p, 1, -10.0);
    gap.rows[1].k = 2;
    assert!(matches!(check_against_block(&m, &gap, &w), Err(GoatRefusal::NotContiguous { position: 1, k: 2 })));
}

/// A synthetic ensemble of `n` members (the `c6a2c1b4` geometry repeated, energies 2e-5 Eh apart)
/// with the table ORCA would print for it.
pub(crate) fn synthetic(n: usize) -> (String, String) {
    let frame: Vec<String> = read("c6a2c1b4", "input.finalensemble.xyz").lines().take(9).skip(2).map(String::from).collect();
    let energies: Vec<f64> = (0..n).map(|k| -7.5871830108 + 2e-5 * k as f64).collect();
    let mut ens = String::new();
    for e in &energies {
        ens += &format!("7\n{e:.10} converged=true\n{}\n", frame.join("\n"));
    }
    let w = boltzmann_weights(&energies, ROOM_TEMPERATURE_K).unwrap();
    let mut out = String::from("\t\t# Final ensemble info #\n\t\tConformer     Energy     Degen.   % total   % cumul.  \n");
    let mut cumul = 0.0;
    for (k, (d, w)) in delta_e_kcal(&energies).iter().zip(&w).enumerate() {
        cumul += 100.0 * w;
        out += &format!("\t\t{k:>9}     {d:.3}\t     1       {:.2}      {cumul:.2}\n", 100.0 * w);
    }
    out += &format!("\n\t\tLowest energy conformer    : {:.6} Eh\n", energies[0]);
    (ens, out)
}

/// 240 members: the first page holds 200 with `next_offset` 200, the second the last 40, and the
/// weights are the whole ensemble's, not the page's. The largest page fits the cap with a 120-byte
/// method level. NEGATIVE CONTROL (`ctl:goat_page_weights`): weight each page on its own (normalise
/// over the page's members) → the page-2 weights differ from the whole ensemble's, red.
#[test]
fn pages_carry_the_whole_ensembles_weights_and_fit() {
    let (ens, out) = synthetic(240);
    let input = format!("! XTB GOAT {}\n* xyz 0 1\n*\n", "TightOpt ".repeat(20));
    let page1 = goat_ensemble_view("j", &input, &ens, Some(out.as_bytes()), None, None).unwrap();
    assert_eq!((page1.members.len(), page1.next_offset, page1.limit), (200, Some(200), GOAT_MEMBERS_MAX));
    assert!(page1.method_level_truncated);
    assert_fits(&page1, "get_goat_ensemble, 200 members");
    let page2 = goat_ensemble_view("j", &input, &ens, Some(out.as_bytes()), Some(200), Some(500)).unwrap();
    assert_eq!((page2.members.len(), page2.next_offset, page2.members[0].member_index), (40, None, 200));
    let energies: Vec<f64> = comment_members(&ens).unwrap().iter().map(|m| m.energy_eh).collect();
    let whole = boltzmann_weights(&energies, ROOM_TEMPERATURE_K).unwrap();
    for m in &page2.members {
        assert_eq!(m.boltzmann_weight_electronic, whole[m.member_index], "[ctl:goat_page_weights] member {}", m.member_index);
    }
    let on_page: f64 = page2.members.iter().map(|m| m.boltzmann_weight_electronic).sum();
    assert!(on_page < 0.5, "[ctl:goat_page_weights] page 2 carries {on_page} of the whole");
    // Past the end: an empty page, no next offset.
    let past = goat_ensemble_view("j", &input, &ens, Some(out.as_bytes()), Some(300), None).unwrap();
    assert_eq!((past.members.len(), past.next_offset), (0, None));
    let v: Value = serde_json::to_value(&page1).unwrap();
    assert_eq!(v["population_check"], "matched_orca_percent_total");
}
