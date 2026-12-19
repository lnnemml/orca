//! G1d Part A — the IRC end's detail (ADR-029 §2a, decision E11) on the real `IRC PATH SUMMARY`
//! blocks of the fixtures (`tests/fixtures/irc/`, provenance in its README: the two research DFT
//! runs `71eb295a` (both directions) and `a7ae475b` (`Direction forward`), the xTB probes `p1c` and
//! `p1e`), and on synthetic blocks built from them. Expected values are the block rows themselves;
//! kcal/mol is checked through ORCA's factor 627.508, inside the tests only.

use super::*;
use crate::parse::irc::tests::fixture;
use crate::parse::irc::IrcBannerScan;
use crate::parse::units::HARTREE_TO_KCAL_MOL;

/// ORCA's print factor, written out in the tests (the code's constant is the thing under test).
const ORCA_FACTOR: f64 = 627.508;

fn output_of(case: &str) -> String {
    std::fs::read_to_string(fixture(case).join("output.out")).unwrap()
}

/// The verdicts and the block of an output text, fed line by line as the streamed pass feeds them.
fn scan(text: &str) -> (IrcSummary, Result<PathBlock, BlockCheck>) {
    let (mut verdicts, mut block) = (IrcBannerScan::default(), PathSummaryScan::default());
    for line in text.lines() {
        verdicts.feed(line);
        block.feed(line);
    }
    (verdicts.finish(), block.finish())
}

fn trj(case: &str, d: IrcDirection) -> TrjRead {
    read_trj(&fixture(case), d)
}

/// The details of `text` against the trajectories of fixture `case`.
fn details_with(text: &str, case: &str) -> (IrcSummary, Vec<String>) {
    let (verdicts, block) = scan(text);
    end_details(verdicts, &block, &trj(case, IrcDirection::B), &trj(case, IrcDirection::F))
}

fn details(case: &str) -> (IrcSummary, Vec<String>) {
    details_with(&output_of(case), case)
}

/// One expected end, copied from its PATH SUMMARY row and the TS row.
struct Want {
    frames: u32,
    e_end: f64,
    e_ts: f64,
    de_kcal_mol: f64,
    max: f64,
    rms: f64,
}

fn assert_end(got: Option<IrcEndDetail>, w: Want, label: &str) {
    let got = got.unwrap_or_else(|| panic!("{label}: no detail"));
    assert_eq!(got.frames, w.frames, "{label}: frames");
    assert!((got.end_minus_ts_eh - (w.e_end - w.e_ts)).abs() < 1e-9, "{label}: E_end − E_TS {}", got.end_minus_ts_eh);
    let kcal = got.end_minus_ts_eh * ORCA_FACTOR;
    assert!((kcal - w.de_kcal_mol).abs() < 1e-3, "{label}: {kcal} kcal/mol against the printed {}", w.de_kcal_mol);
    assert_eq!((got.max_grad_eh_per_bohr, got.rms_grad_eh_per_bohr), (w.max, w.rms), "{label}: the end row's gradient");
}

// ───────────────────────────── the values ─────────────────────────────

/// Every real end equals its PATH SUMMARY row: `frames` = the rows on its side of the TS (= its trj
/// frame count), `end_minus_ts_eh` = E(end) − E(TS) from the `E(Eh)` column (sign: negative = below
/// the TS; ×627.508 gives the printed dE), the gradients = the end row's last two numbers. No warning
/// on any real run: a direction that did not run (the forward-only run's B) leaves its detail `None`
/// with no warning (ADR-029 E12). NEGATIVE CONTROL (`ctl:absent_warn`): write the warning for
/// `EndCheck::Absent` in `end_details` again → red.
#[test]
fn every_real_end_detail_equals_its_path_summary_row() {
    // r2SCAN-3c, both directions: TS row 21, B rows 1–20 (end row 1), F rows 22–40 (end row 40).
    let (s, warnings) = details("dft-71eb295a");
    assert!(warnings.is_empty(), "{warnings:?}");
    let e_ts = -1048.821370;
    assert_end(s.backward_detail, Want { frames: 20, e_end: -1048.824085, e_ts, de_kcal_mol: -1.703300, max: 0.003272, rms: 0.000549 }, "71eb B");
    assert_end(s.forward_detail, Want { frames: 19, e_end: -1048.835098, e_ts, de_kcal_mol: -8.614264, max: 0.001265, rms: 0.000498 }, "71eb F");

    // wB97X-3c `Direction forward`: the TS is row 1, F rows 2–7; no B end.
    let (s, warnings) = details("dft-a7ae475b");
    let e_ts = -138.302557;
    assert_end(s.forward_detail, Want { frames: 6, e_end: -138.304752, e_ts, de_kcal_mol: -1.377478, max: 0.001560, rms: 0.000473 }, "a7ae F");
    assert_eq!(s.backward_detail, None, "a7ae: B did not run");
    assert_eq!(warnings, Vec::<String>::new(), "[ctl:absent_warn] a7ae: not run is no parse warning (E12)");

    // xTB HCOH: TS row 21, B 20 rows (MaxIter), F 14 rows; |dE| ≥ 10 shifts the columns.
    let (s, warnings) = details("p1c-h2co-irc");
    assert!(warnings.is_empty(), "{warnings:?}");
    let e_ts = -6.988200;
    assert_end(s.backward_detail, Want { frames: 20, e_end: -7.102635, e_ts, de_kcal_mol: -71.808500, max: 0.004744, rms: 0.001921 }, "p1c B");
    assert_end(s.forward_detail, Want { frames: 14, e_end: -7.096175, e_ts, de_kcal_mol: -67.754977, max: 0.001080, rms: 0.000448 }, "p1c F");

    // xTB `! OptTS IRC`: TS row 27 (the optimized TS), 26 rows each side.
    let (s, warnings) = details("p1e-hcn-optts-irc");
    assert!(warnings.is_empty(), "{warnings:?}");
    let e_ts = -5.387374;
    assert_end(s.backward_detail, Want { frames: 26, e_end: -5.504058, e_ts, de_kcal_mol: -73.220419, max: 0.001023, rms: 0.000499 }, "p1e B");
    assert_end(s.forward_detail, Want { frames: 26, e_end: -5.472144, e_ts, de_kcal_mol: -53.193928, max: 0.000808, rms: 0.000441 }, "p1e F");

    // The verdicts are passed through unchanged.
    assert_eq!((s.forward, s.backward), (IrcEndVerdict::Converged, IrcEndVerdict::Converged));
}

/// The end row is located relative to the TS row, never by position alone: in the forward-only run
/// the first row is the TS, so there is no B end row, and the F end row is row 7 with 6 frames; with
/// both directions B is row 1 (20 frames) and F row 40 (19). NEGATIVE CONTROL (`ctl:end_row`): take
/// the B end as the first row regardless of the TS index (drop `if t > 0` in `end_row`) → the
/// forward-only block gives a B end row (the TS row) → red. Through `end_details` the a7ae B detail
/// stays `None` even then: check 1 (verdict absent) and check 4 (no B trj energy) also hold it.
#[test]
fn the_end_row_is_located_from_the_ts_row() {
    let (_, fwd) = scan(&output_of("dft-a7ae475b"));
    let fwd = fwd.unwrap();
    assert_eq!((fwd.rows, fwd.ts_index), (7, 0));
    assert_eq!(end_row(IrcDirection::B, &fwd), None, "[ctl:end_row] a forward-only run has no B end row");
    let (f, frames) = end_row(IrcDirection::F, &fwd).unwrap();
    assert_eq!((f.step, frames, f.e_eh), (7, 6, -138.304752));

    let (_, both) = scan(&output_of("dft-71eb295a"));
    let both = both.unwrap();
    assert_eq!((both.rows, both.ts_index), (40, 20));
    let (b, frames) = end_row(IrcDirection::B, &both).unwrap();
    assert_eq!((b.step, frames), (1, 20));
    let (f, frames) = end_row(IrcDirection::F, &both).unwrap();
    assert_eq!((f.step, frames), (40, 19));
}

/// The TS row's own gradient is never read as data: the forward-only run prints `0.000000 0.000000`
/// on its TS row (although the SCF gradient there was 5e-5), and the F detail carries the F end
/// row's gradient, not that placeholder.
#[test]
fn the_ts_row_gradient_is_not_read_as_data() {
    let (_, block) = scan(&output_of("dft-a7ae475b"));
    let ts = block.unwrap().ts;
    assert_eq!((ts.max_grad_eh_per_bohr, ts.rms_grad_eh_per_bohr), (0.0, 0.0), "the placeholder is there");
    let f = details("dft-a7ae475b").0.forward_detail.unwrap();
    assert_eq!((f.max_grad_eh_per_bohr, f.rms_grad_eh_per_bohr), (0.001560, 0.000473));
    assert_ne!(f.max_grad_eh_per_bohr, ts.max_grad_eh_per_bohr);
}

// ───────────────────────────── synthetic blocks ─────────────────────────────

/// A block row for re-emission: `E`, `dE`, max|G|, RMS, tagged.
#[derive(Clone, Copy)]
struct Row {
    e: f64,
    de: f64,
    max: f64,
    rms: f64,
    ts: bool,
}

/// The rows of a fixture's block, as the scan reads them.
fn rows_of(case: &str) -> Vec<Row> {
    let text = output_of(case);
    let start = text.lines().position(|l| l.trim() == TITLE).unwrap();
    text.lines()
        .skip(start)
        .filter_map(parse_row)
        .map(|(r, ts)| Row { e: r.e_eh, de: r.de_kcal_mol, max: r.max_grad_eh_per_bohr, rms: r.rms_grad_eh_per_bohr, ts })
        .collect()
}

/// The rows with the TS tag on row `k` and every dE recomputed against it at ORCA's factor (6 dp).
fn with_ts_at(rows: &[Row], k: usize) -> Vec<Row> {
    let e_ts = rows[k].e;
    rows.iter()
        .enumerate()
        .map(|(i, r)| Row { de: ((r.e - e_ts) * ORCA_FACTOR * 1e6).round() / 1e6, ts: i == k, ..*r })
        .collect()
}

/// A block as ORCA prints it (header verbatim, `Step` 1..N), then the terminator.
fn block_text(rows: &[Row]) -> String {
    let mut s = String::from(
        "---------------------------------------------------------------\n                       IRC PATH SUMMARY              \n---------------------------------------------------------------\nAll gradients are in Eh/Bohr.\n\nStep        E(Eh)      dE(kcal/mol)  max(|G|)   RMS(G) \n",
    );
    for (i, r) in rows.iter().enumerate() {
        let tag = if r.ts { " <= TS" } else { "" };
        s += &format!("{:4} {:16.6} {:12.6} {:11.6} {:9.6}{tag}\n", i + 1, r.e, r.de, r.max, r.rms);
    }
    s + "\n--------------------------------\nSUGGESTED CITATIONS FOR THIS RUN\n"
}

/// Both directions ran (the verdicts of `71eb295a`).
fn both_ran() -> IrcSummary {
    IrcSummary::verdicts(IrcEndVerdict::Converged, IrcEndVerdict::MaxIterations)
}

fn details_of_rows(rows: &[Row], b: &TrjRead, f: &TrjRead) -> (IrcSummary, Vec<String>) {
    let (_, block) = scan(&block_text(rows));
    end_details(both_ran(), &block, b, f)
}

/// The re-emitted real block reads exactly as the original (the synthetic tests start from truth).
#[test]
fn the_re_emitted_block_reads_as_the_original() {
    let case = "dft-71eb295a";
    let rows = rows_of(case);
    assert_eq!(rows.len(), 40);
    let real = details(case).0;
    let again = details_of_rows(&rows, &trj(case, IrcDirection::B), &trj(case, IrcDirection::F)).0;
    assert_eq!(again, real);
    assert!(real.forward_detail.is_some() && real.backward_detail.is_some());
}

/// The TS index is pinned to the trajectory counts (`t == |B trj|`, `N − 1 − t == |F trj|`):
/// (a) the tag moved one row (dE recomputed, so checks 4–6 pass) and (b) the TS row lost with the
/// tag on its B-side neighbour (only `t == |B trj|` can see it: `N − 1 − t` still equals the F
/// count) both leave both details `None`, naming the pin; so do the two F-side cases only
/// `N − 1 − t == |F trj|` can see, where `t` still equals the B count: (c) the first F-side row lost
/// (18 rows after the TS for a 19-frame F trajectory; every other check still passes) and (d) an F
/// trajectory one frame longer than the rows after the TS. NEGATIVE CONTROLS: `ctl:ts_pin` — drop
/// the `t != b_frames` comparison in `end_detail` → case (b) stores a detail (B with 19 frames for
/// a 20-frame trajectory) → red; `ctl:ts_pin_f` — drop `|| after != f_frames` → cases (c) and (d)
/// store both details → red. Case (a) fails on both comparisons, so it stays red under either.
#[test]
fn the_ts_index_is_pinned_to_the_trajectory_counts() {
    let case = "dft-71eb295a";
    let (b, f) = (trj(case, IrcDirection::B), trj(case, IrcDirection::F));
    assert_eq!((b.count(IrcDirection::B).unwrap(), f.count(IrcDirection::F).unwrap()), (20, 19));
    let rows = rows_of(case);
    assert!(rows[20].ts, "the real TS is row 21");

    let moved = with_ts_at(&rows, 21);
    let mut lost = rows.clone();
    lost.remove(20);
    let lost = with_ts_at(&lost, 19);
    let mut lost_f = rows.clone();
    lost_f.remove(21);
    let long_f = TrjRead::Frames { count: 20, last_energy_eh: f.last_energy_eh() };
    let cases = [("moved", moved, &f, "ctl:ts_pin"), ("lost", lost, &f, "ctl:ts_pin"), ("lost F row", lost_f, &f, "ctl:ts_pin_f"), ("long F trj", rows, &long_f, "ctl:ts_pin_f")];
    for (label, rows, f, ctl) in cases {
        let (s, warnings) = details_of_rows(&rows, &b, f);
        assert_eq!((s.forward_detail, s.backward_detail), (None, None), "[{ctl}] {label}: a detail was stored");
        assert_eq!(warnings.len(), 2, "{label}: {warnings:?}");
        assert!(warnings.iter().all(|w| w.contains("the TS row is not pinned to the trajectories")), "{label}: {warnings:?}");
    }
}

/// Each end is checked against its OWN trajectory: with the two trajectories' last energies swapped
/// (counts kept, so the pin passes) neither end matches and both details are `None`. NEGATIVE
/// CONTROL (`ctl:own_trj`): compare each end with the OTHER direction's trajectory in `end_detail`
/// → the swap matches and both details are stored → red.
#[test]
fn each_end_is_checked_against_its_own_trajectory() {
    let case = "dft-71eb295a";
    let (b, f) = (trj(case, IrcDirection::B), trj(case, IrcDirection::F));
    let (b_e, f_e) = (b.last_energy_eh(), f.last_energy_eh());
    assert_eq!((b_e, f_e), (Some(-1048.824084682060), Some(-1048.835098027946)));
    let swapped_b = TrjRead::Frames { count: 20, last_energy_eh: f_e };
    let swapped_f = TrjRead::Frames { count: 19, last_energy_eh: b_e };
    let (s, warnings) = details_of_rows(&rows_of(case), &swapped_b, &swapped_f);
    assert_eq!((s.forward_detail, s.backward_detail), (None, None), "[ctl:own_trj]");
    assert!(warnings.iter().all(|w| w.contains("rounded to 6 decimals")), "{warnings:?}");
    assert!(warnings[0].contains("`input_IRC_F_trj.xyz`") && warnings[1].contains("`input_IRC_B_trj.xyz`"), "{warnings:?}");
}

/// The trajectory's 12-decimal energy is compared with the row's 6 after rounding: −1048.8240846821
/// rounds to the row's −1048.824085; a last frame 1 µEh off, or with no energy in its comment, fails.
#[test]
fn the_trajectory_energy_is_compared_after_rounding() {
    let case = "dft-71eb295a";
    let rows = rows_of(case);
    let f = trj(case, IrcDirection::F);
    let with_b = |e: Option<f64>| details_of_rows(&rows, &TrjRead::Frames { count: 20, last_energy_eh: e }, &f).0.backward_detail;
    assert!(with_b(Some(-1048.824084682060)).is_some());
    assert!(with_b(Some(-1048.8240845001)).is_some(), "rounds to …085");
    assert!(with_b(Some(-1048.8240844999)).is_none(), "rounds to …084");
    assert!(with_b(Some(-1048.824086)).is_none());
    assert!(with_b(None).is_none());
}

/// The cross-check uses ORCA's print factor 627.508, not the app's 627.5094740631: a dE column off
/// by 2e-3 kcal/mol fails, a real block passes, and so does a synthetic end 1.000000 Eh below the TS
/// printed at 627.508 (dE −627.508000, a 3-digit dE: the columns shift again). With the CODATA
/// factor that end's residual is 1.47e-3 kcal/mol, over the 1e-3 budget (shown below). NEGATIVE
/// CONTROL (`ctl:de_factor`): use `HARTREE_TO_KCAL_MOL` for the check in `end_detail` → the 1 Eh end
/// is refused → red.
#[test]
fn the_cross_check_uses_orcas_print_factor() {
    let case = "dft-71eb295a";
    let rows = rows_of(case);
    let (b, f) = (trj(case, IrcDirection::B), trj(case, IrcDirection::F));

    // dE off by 2e-3 on the B end row: B refused, F kept.
    let mut off = rows.clone();
    off[0].de += 2e-3;
    let (s, warnings) = details_of_rows(&off, &b, &f);
    assert_eq!(s.backward_detail, None);
    assert!(s.forward_detail.is_some());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with(&end_warning_prefix(IrcDirection::B)) && warnings[0].contains("over the 1e-3 budget"), "{warnings:?}");

    // A 1 Eh drop, printed at ORCA's factor, with the B trajectory ending there.
    let e_ts = rows[20].e;
    let mut deep = rows.clone();
    deep[0].e = ((e_ts - 1.0) * 1e6).round() / 1e6;
    deep[0].de = ((deep[0].e - e_ts) * ORCA_FACTOR * 1e6).round() / 1e6;
    assert_eq!(format!("{:.6}", deep[0].de), "-627.508000");
    let deep_b = TrjRead::Frames { count: 20, last_energy_eh: Some(deep[0].e) };
    let (s, warnings) = details_of_rows(&deep, &deep_b, &f);
    assert!(warnings.is_empty(), "[ctl:de_factor] {warnings:?}");
    let d = s.backward_detail.expect("[ctl:de_factor] the 1 Eh end passes at 627.508");
    assert!((d.end_minus_ts_eh + 1.0).abs() < 1e-9);
    // The residual budget: the app's factor would miss the printed dE by more than 1e-3 here.
    let codata_residual = (deep[0].de - d.end_minus_ts_eh * HARTREE_TO_KCAL_MOL).abs();
    assert!(codata_residual > DE_CROSS_CHECK_KCAL_MOL, "{codata_residual}");
    assert!((codata_residual - 1.474e-3).abs() < 1e-5, "{codata_residual}");
}

/// The TS row is the dE reference: a TS row whose dE is not exactly 0.000000 leaves both details
/// `None`.
#[test]
fn a_ts_row_with_a_nonzero_de_is_refused() {
    let case = "dft-71eb295a";
    let mut rows = rows_of(case);
    rows[20].de = 0.000001;
    let (s, warnings) = details_of_rows(&rows, &trj(case, IrcDirection::B), &trj(case, IrcDirection::F));
    assert_eq!((s.forward_detail, s.backward_detail), (None, None));
    assert!(warnings.iter().all(|w| w.contains("the TS row's dE is 0.000001")), "{warnings:?}");
}

// ───────────────────────────── block-level failures ─────────────────────────────

/// The real `71eb295a` output with `edit` applied to its lines.
fn edited_output(edit: impl FnOnce(&mut Vec<String>)) -> String {
    let mut lines: Vec<String> = output_of("dft-71eb295a").lines().map(str::to_string).collect();
    edit(&mut lines);
    lines.join("\n") + "\n"
}

/// The index of the first line of the real output containing `needle`.
fn line_of(lines: &[String], needle: &str) -> usize {
    lines.iter().position(|l| l.contains(needle)).unwrap()
}

/// Each block-level failure leaves BOTH details `None` and records one warning naming the check:
/// a missing TS tag, two TS tags, two blocks, no block, the `Eh/Bohr` line missing, a column header
/// without `E(Eh)` or `dE(kcal/mol)`, a gap in `Step`. NEGATIVE CONTROL (`ctl:block_header`): drop
/// the `columns` check in `PathSummaryScan::finish` → the header without `E(Eh)` stores both
/// details → red.
#[test]
fn a_block_level_failure_leaves_both_details_absent_and_names_the_check() {
    let tag = " <= TS";
    let cases: Vec<(&str, String, &str)> = vec![
        ("no TS tag", edited_output(|l| { let i = line_of(l, tag); l[i] = l[i].replace(tag, ""); }), "exactly one row tagged ` <= TS`, found 0"),
        ("two TS tags", edited_output(|l| { let i = line_of(l, tag); l[i + 1].push_str(tag); }), "exactly one row tagged ` <= TS`, found 2"),
        ("two blocks", edited_output(|l| {
            let start = line_of(l, TITLE) - 1;
            let block: Vec<String> = l[start..].to_vec();
            l.extend(block);
        }), "exactly one `IRC PATH SUMMARY` block, found 2"),
        ("no block", edited_output(|l| { let i = line_of(l, TITLE); l.truncate(i); }), "exactly one `IRC PATH SUMMARY` block, found 0"),
        ("no Eh/Bohr line", edited_output(|l| { let i = line_of(l, EH_PER_BOHR); l.remove(i); }), "`All gradients are in Eh/Bohr.` is missing"),
        ("Eh/Angstrom", edited_output(|l| { let i = line_of(l, EH_PER_BOHR); l[i] = "All gradients are in Eh/Angstrom.".into(); }), "`All gradients are in Eh/Bohr.` is missing"),
        ("header without E(Eh)", edited_output(|l| { let i = line_of(l, "Step "); l[i] = l[i].replace(" E(Eh) ", " E(au) "); }), "does not carry both `E(Eh)` and `dE(kcal/mol)`"),
        ("header without dE(kcal/mol)", edited_output(|l| { let i = line_of(l, "Step "); l[i] = l[i].replace("dE(kcal/mol)", "dE(kJ/mol)"); }), "does not carry both `E(Eh)` and `dE(kcal/mol)`"),
        ("gap in Step", edited_output(|l| { let i = line_of(l, tag) + 1; l[i] = l[i].replacen("  22 ", "  23 ", 1); }), "`Step` does not run 1..N: row 22 is numbered 23"),
    ];
    // The unedited output passes (the edits are what fails).
    let (s, warnings) = details("dft-71eb295a");
    assert!(s.forward_detail.is_some() && s.backward_detail.is_some() && warnings.is_empty());
    for (label, text, check) in cases {
        let (s, warnings) = details_with(&text, "dft-71eb295a");
        assert_eq!((s.forward_detail, s.backward_detail), (None, None), "[ctl:block_header] {label}: a detail was stored");
        assert_eq!((s.forward, s.backward), (IrcEndVerdict::Converged, IrcEndVerdict::MaxIterations), "{label}: the verdicts are kept");
        assert_eq!(warnings.len(), 1, "{label}: {warnings:?}");
        assert!(warnings[0].starts_with(BLOCK_WARNING_PREFIX) && warnings[0].contains(check), "{label}: {warnings:?}");
    }
}

/// An output that ends inside the block's rows is a cut block: one block-level warning, both
/// details `None`, the verdicts kept. Here `output.out` stops mid-way through the last row's RMS
/// (`0.000498` cut to `0.0004`, no newline after it), so the cut row still parses as a row and every
/// other check passes. NEGATIVE CONTROL (`ctl:block_unterminated`): drop the `At::Rows` check in
/// `PathSummaryScan::finish` → the F detail is stored with the truncated RMS 0.0004 → red.
#[test]
fn a_block_cut_inside_its_rows_leaves_both_details_absent() {
    let case = "dft-71eb295a";
    let text = output_of(case);
    // The last occurrence: the F iteration listing above the block prints the same numbers.
    let end_row = text.rfind("0.001265  0.000498").unwrap();
    let cut_at = end_row + "0.001265  0.0004".len();
    let cut = &text[..cut_at];
    assert!(cut.ends_with("  40     -1048.835098   -8.614264    0.001265  0.0004"), "{:?}", &cut[cut.len() - 60..]);
    let (s, warnings) = details_with(cut, case);
    assert_eq!(s.forward_detail.map(|d| d.rms_grad_eh_per_bohr), None, "[ctl:block_unterminated] a truncated RMS was stored");
    assert_eq!((s.forward_detail, s.backward_detail), (None, None), "[ctl:block_unterminated]");
    assert_eq!((s.forward, s.backward), (IrcEndVerdict::Converged, IrcEndVerdict::MaxIterations), "the verdicts are kept");
    assert_eq!(warnings, vec![format!("{BLOCK_WARNING_PREFIX}the output ends inside the block's rows, after row 40, with no line after them: the block is cut")]);

    // The same block with its terminating line passes: the line after the last row is what closes it.
    let whole = &text[..end_row + "0.001265  0.000498\n\n".len()];
    let (s, warnings) = details_with(whole, case);
    assert!(warnings.is_empty() && s.forward_detail.is_some() && s.backward_detail.is_some(), "{warnings:?}");
}

/// Rows are split on whitespace (the columns shift when |dE| ≥ 10, measured), the tag must be
/// exactly `<= TS` at the end, a number must be finite, and the block ends at the first line that is
/// not a row: a row-shaped line after the blank line does not extend it.
#[test]
fn rows_are_whitespace_tokens_and_the_block_ends_at_the_first_non_row() {
    let row = |l: &str| parse_row(l).map(|(r, ts)| (r.step, r.e_eh, r.de_kcal_mol, r.max_grad_eh_per_bohr, r.rms_grad_eh_per_bohr, ts));
    assert_eq!(row("  10        -7.090864   -64.422469    0.017171  0.008376"), Some((10, -7.090864, -64.422469, 0.017171, 0.008376, false)));
    assert_eq!(row("  20        -6.990116   -1.202308    0.025128  0.011433"), Some((20, -6.990116, -1.202308, 0.025128, 0.011433, false)));
    assert_eq!(row("  21        -6.988200    0.000000    0.000006  0.000003 <= TS"), Some((21, -6.9882, 0.0, 0.000006, 0.000003, true)));
    for bad in [
        "  21  -6.988200  0.000000  0.000006  0.000003 <= TS!",
        "  21  -6.988200  0.000000  0.000006  0.000003 <=TS",
        "  21  -6.988200  0.000000  0.000006  0.000003 <= TS x",
        "  21  -6.988200  0.000000  0.000006",
        "  21  NaN  0.000000  0.000006  0.000003",
        "  -1  -6.988200  0.000000  0.000006  0.000003",
        "",
        "--------------------------------",
    ] {
        assert_eq!(row(bad), None, "{bad:?}");
    }
    let rows = rows_of("dft-71eb295a");
    let tail = format!("{}   41     -1048.900000   -50.000000    0.000001  0.000001\n", block_text(&rows));
    let (_, block) = scan(&tail);
    assert_eq!(block.unwrap().rows, 40, "the line after the terminator is not a row of the block");
}

// ───────────────────────────── the trajectories ─────────────────────────────

/// A trajectory that cannot be read gives `None` plus a warning naming the file, never an error: the
/// TS cannot be pinned without both counts, so both details are `None`. A file the tokenizer did not
/// read to its end (a blank line between frames) is unreadable too — its count would be short.
#[test]
fn an_unreadable_trajectory_gives_absent_details_with_a_warning() {
    let case = "dft-71eb295a";
    let f = trj(case, IrcDirection::F);
    let (verdicts, block) = scan(&output_of(case));
    let unreadable = TrjRead::Unreadable("io reading x: permission denied".into());
    let (s, warnings) = end_details(verdicts, &block, &unreadable, &f);
    assert_eq!((s.forward_detail, s.backward_detail), (None, None));
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings.iter().all(|w| w.contains("`input_IRC_B_trj.xyz` could not be read (io reading x: permission denied)")), "{warnings:?}");

    let text = std::fs::read_to_string(fixture(case).join(IrcDirection::B.trj_file_name())).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.insert(28, ""); // line 29, after frame 0 (26 atoms + 2 lines)
    let cut = XyzFile::parse(&(lines.join("\n") + "\n")).unwrap();
    assert_eq!(cut.frame_count(), 1);
    match trj_of(&cut) {
        TrjRead::Unreadable(reason) => assert!(reason.contains("not read to its end: line 30"), "{reason}"),
        other => panic!("expected an unreadable trajectory, got {other:?}"),
    }
    assert_eq!(read_trj(&fixture("dft-a7ae475b"), IrcDirection::B), TrjRead::Missing);
}

// ───────────────────────────── the stored shape ─────────────────────────────

/// The shape is additive: a literal v8 `irc` row reads back with its verdicts and both details
/// `None`; a v9 summary round-trips with its details. NEGATIVE CONTROL (`ctl:v8_shape`): see the
/// report — removing `#[serde(default)]` alone does not turn this red (serde reads a missing
/// `Option` field as `None`); making a detail field required (`#[serde(deserialize_with)]` without
/// a default) does.
#[test]
fn a_v8_irc_row_still_reads() {
    let v8: IrcSummary = serde_json::from_str(r#"{"forward":"converged","backward":"max_iterations"}"#).expect("[ctl:v8_shape] a v8 row must read");
    assert_eq!(v8, IrcSummary::verdicts(IrcEndVerdict::Converged, IrcEndVerdict::MaxIterations));
    assert_eq!((v8.forward_detail, v8.backward_detail), (None, None));

    let v9 = details("dft-71eb295a").0;
    let json = serde_json::to_string(&v9).unwrap();
    assert!(json.contains("\"forward_detail\":{\"frames\":19,\"end_minus_ts_eh\":"), "{json}");
    assert_eq!(serde_json::from_str::<IrcSummary>(&json).unwrap(), v9);
}
