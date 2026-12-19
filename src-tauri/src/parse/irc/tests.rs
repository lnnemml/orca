//! G1 Part A — the IRC verdict scan and the endpoint reader, on real files
//! (`tests/fixtures/irc/`, provenance in its README): the xTB probes `p1c` (HCOH → H₂ + CO: F
//! converged, B stopped at MaxIter 20), `p1d` (HCN with the atoms permuted), `p1e` (`! OptTS IRC`),
//! and the two research DFT runs `71eb295a` (both directions) and `a7ae475b` (`Direction forward`).

use std::path::{Path, PathBuf};

use super::*;
use crate::parse::property::PropertyFile;

pub(crate) fn fixture(case: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/irc").join(case)
}

/// The verdicts of a fixture's `output.out` excerpt, fed line by line as the streamed pass feeds them.
fn verdicts(case: &str) -> IrcSummary {
    let text = std::fs::read_to_string(fixture(case).join("output.out")).unwrap();
    let mut scan = IrcBannerScan::default();
    for line in text.lines() {
        scan.feed(line);
    }
    scan.finish()
}

type Geometry = (Vec<String>, Vec<[f64; 3]>);

/// The TS as the app stores it: `final_geometry`, the last `$Geometry` of `input.property.txt`,
/// Bohr → Å by its unit literal.
pub(crate) fn ts_of_property(dir: &Path) -> Geometry {
    let g = PropertyFile::from_path(&dir.join("input.property.txt")).unwrap().last_geometry_witness().unwrap();
    (g.atoms.iter().map(|a| a.element.clone()).collect(), g.atoms.iter().map(|a| a.xyz.map(|c| c.angstrom())).collect())
}

/// A TS from an xyz file (`ts.xyz`: the probe's input TS).
fn ts_of_xyz(path: &Path) -> Geometry {
    XyzFile::from_path(path).unwrap().first_frame().unwrap()
}

fn read(case: &str, d: IrcDirection, ts: &Geometry) -> Result<IrcEndpoint, IrcEndError> {
    read_endpoint(&fixture(case), d, &ts.0, &ts.1)
}

fn max_abs(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).flat_map(|(p, q)| (0..3).map(move |k| (p[k] - q[k]).abs())).fold(0.0, f64::max)
}

// ───────────────────────────── the verdict ─────────────────────────────

/// Each direction's verdict comes from the banner under its own heading. NEGATIVE CONTROL
/// (`ctl:heading`): swap the two headings in `IrcDirection::heading` → `p1c` reads F MaxIterations /
/// B Converged and `a7ae475b` reads F Absent / B Converged → red.
#[test]
fn each_direction_takes_the_banner_under_its_own_heading() {
    use IrcEndVerdict::*;
    let want = |f, b| IrcSummary { forward: f, backward: b };
    assert_eq!(verdicts("p1c-h2co-irc"), want(Converged, MaxIterations), "[ctl:heading] HCOH: F converged, B MaxIter 20");
    assert_eq!(verdicts("dft-a7ae475b"), want(Converged, Absent), "[ctl:heading] `Direction forward`: no BACKWARD heading");
    assert_eq!(verdicts("dft-71eb295a"), want(Converged, MaxIterations), "r2SCAN-3c: F converged, B MaxIter");
    assert_eq!(verdicts("p1d-hcn-permuted"), want(Converged, Converged), "HCN MaxIter 100");
    assert_eq!(verdicts("p1e-hcn-optts-irc"), want(Converged, Converged), "OptTS IRC");
}

/// A heading with no banner after it is `Unknown`; an output with no heading is `Absent`/`Absent`; a
/// banner with no open heading is not assigned; a banner closes its direction, so a second banner
/// does not overwrite it; a heading seen again is judged by its last occurrence.
#[test]
fn the_verdict_edges_are_honest() {
    use IrcEndVerdict::*;
    let scan = |text: &str| {
        let mut s = IrcBannerScan::default();
        text.lines().for_each(|l| s.feed(l));
        s.finish()
    };
    let fwd = "         *                          FORWARD IRC                      *\n";
    let bwd = "         *                          BACKWARD IRC                     *\n";
    let conv = "                      ***            THE IRC HAS CONVERGED          ***\n";
    let max = "         *  MAXIMUM NUMBER OF ITERATIONS REACHED - STOPPING IRC RUN  *\n";
    let both = |f, b| IrcSummary { forward: f, backward: b };
    assert_eq!(scan(""), both(Absent, Absent));
    assert_eq!(scan("Storing full IRC trajectory in .... input_IRC_Full_trj.xyz\n IRC PATH SUMMARY\n"), both(Absent, Absent));
    assert_eq!(scan(&format!("{fwd}    0  -6.99\n")), both(Unknown, Absent), "a heading cut off before its banner");
    assert_eq!(scan(&format!("{conv}{fwd}")), both(Unknown, Absent), "a banner before any heading is not assigned");
    assert_eq!(scan(&format!("{fwd}{conv}{max}")), both(Converged, Absent), "a banner closes its direction");
    assert_eq!(scan(&format!("{fwd}{max}{bwd}{conv}")), both(MaxIterations, Converged));
    assert_eq!(scan(&format!("{fwd}{max}{fwd}{conv}")), both(Converged, Absent), "the last heading decides");
    // Not a heading: the text must be exactly the direction between the stars.
    assert_eq!(scan("   * FORWARD IRC STEP *\n"), both(Absent, Absent));
}

// ───────────────────────────── the endpoint ─────────────────────────────

/// The endpoint is the LAST frame of the direction's trajectory, and on the xTB probe it equals the
/// one-frame `_IRC_F.xyz` / `_IRC_B.xyz` to ≤ 5e-7 Å per component (the trj's 6-decimal truncation).
/// NEGATIVE CONTROL (`ctl:last`): return the first frame instead → off by 1.1 Å → red.
#[test]
fn the_endpoint_is_the_last_frame_and_equals_the_one_frame_xyz() {
    let dir = fixture("p1c-h2co-irc");
    let ts = ts_of_property(&dir);
    for (d, xyz, frames) in [(IrcDirection::F, "input_IRC_F.xyz", 14), (IrcDirection::B, "input_IRC_B.xyz", 20)] {
        let end = read("p1c-h2co-irc", d, &ts).unwrap();
        let trj = XyzFile::from_path(&dir.join(d.trj_file_name())).unwrap().frames_witness();
        assert_eq!(end.frames, frames);
        assert_eq!((&end.elements, &end.xyz_angstrom), (&trj[frames - 1].0, &trj[frames - 1].1), "the last frame");
        let one = ts_of_xyz(&dir.join(xyz));
        assert_eq!(end.elements, one.0);
        let off = max_abs(&end.xyz_angstrom, &one.1);
        assert!(off <= 5e-7, "[ctl:last] {d:?}: {off} Å from {xyz}");
    }
}

/// The unit witness on every real file: the first frame's median ratio to the TS is inside
/// [0.92, 1.08] (measured 0.997–1.005 xTB, 0.999–1.002 DFT). The TS is `final_geometry` (the property
/// file's last `$Geometry`): the input TS for `! IRC`, the optimized TS for `! OptTS IRC`.
#[test]
fn every_real_first_frame_passes_the_unit_witness() {
    let cases: [(&str, &[IrcDirection]); 4] = [
        ("p1c-h2co-irc", &[IrcDirection::F, IrcDirection::B]),
        ("p1e-hcn-optts-irc", &[IrcDirection::F, IrcDirection::B]),
        ("dft-71eb295a", &[IrcDirection::F, IrcDirection::B]),
        ("dft-a7ae475b", &[IrcDirection::F]),
    ];
    for (case, dirs) in cases {
        let ts = ts_of_property(&fixture(case));
        for d in dirs {
            let end = read(case, *d, &ts).unwrap_or_else(|e| panic!("{case} {d:?}: {e}"));
            assert!((0.99..=1.01).contains(&end.first_frame_ratio), "{case} {d:?}: {}", end.first_frame_ratio);
        }
    }
    // The permuted probe against its own (permuted) TS.
    let ts = ts_of_xyz(&fixture("p1d-hcn-permuted").join("ts.xyz"));
    for d in [IrcDirection::F, IrcDirection::B] {
        read("p1d-hcn-permuted", d, &ts).unwrap();
    }
}

/// A trajectory written in the wrong unit is refused, naming the ratio and the Bohr↔Å signature: the
/// real files scaled ×1.889 (a skipped Bohr→Å) and ×0.529 (a spurious Å→Bohr). NEGATIVE CONTROL
/// (`ctl:first`): take the witness from the LAST frame instead of the first → the real HCOH B end
/// (ratio ≈ 1.50 to the TS) is refused → red.
#[test]
fn a_scaled_trajectory_fails_the_unit_witness_and_the_real_b_end_passes() {
    let dir = fixture("p1c-h2co-irc");
    let ts = ts_of_property(&dir);
    // The real B end: the endpoint itself sits at ratio ≈ 1.50 of the TS, which only the first frame
    // can tell apart from a unit error.
    let b = read("p1c-h2co-irc", IrcDirection::B, &ts).expect("[ctl:first] the real HCOH B end must pass");
    assert!((0.99..=1.01).contains(&b.first_frame_ratio));
    for case in ["p1c-h2co-irc", "dft-71eb295a"] {
        let ts = ts_of_property(&fixture(case));
        for d in [IrcDirection::F, IrcDirection::B] {
            let text = std::fs::read_to_string(fixture(case).join(d.trj_file_name())).unwrap();
            for factor in [1.0 / crate::parse::units::Angstrom::BOHR_TO_ANGSTROM, crate::parse::units::Angstrom::BOHR_TO_ANGSTROM] {
                let scaled = XyzFile::parse(&scale_xyz(&text, factor)).unwrap();
                match endpoint_of(&scaled, d.trj_file_name(), &ts.0, &ts.1) {
                    Err(e @ IrcEndError::UnitCheck { ratio: Some(r) }) => {
                        assert!((r / factor - 1.0).abs() < 0.02, "{case} {d:?} ×{factor}: ratio {r}");
                        let m = e.to_string();
                        assert!(m.contains(&format!("{r:.4}")) && m.contains("1.889") && m.contains("0.529"), "{m}");
                    }
                    other => panic!("{case} {d:?} ×{factor}: expected a unit-check refusal, got {other:?}"),
                }
            }
        }
    }
}

/// Every coordinate of an xyz text multiplied by `factor` (rows of four tokens; other lines kept).
fn scale_xyz(text: &str, factor: f64) -> String {
    text.lines()
        .map(|l| {
            let t: Vec<&str> = l.split_whitespace().collect();
            match t.as_slice() {
                [el, x, y, z] if x.parse::<f64>().is_ok() => {
                    let s = |v: &str| v.parse::<f64>().unwrap() * factor;
                    format!("{el} {:.8} {:.8} {:.8}", s(x), s(y), s(z))
                }
                _ => l.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The atom order is asserted, not assumed: the permuted probe's trajectory against the TS in the
/// other order (C, N, H) is refused at atom 0, and a TS with one atom fewer is refused on the count.
#[test]
fn a_trajectory_in_another_atom_order_or_count_is_refused() {
    let ts_cnh = ts_of_property(&fixture("p1e-hcn-optts-irc"));
    assert_eq!(ts_cnh.0, ["C", "N", "H"]);
    match read("p1d-hcn-permuted", IrcDirection::F, &ts_cnh) {
        Err(IrcEndError::Element { frame: 0, atom: 0, got, want, .. }) => assert_eq!((got.as_str(), want.as_str()), ("H", "C")),
        other => panic!("expected an element-order refusal, got {other:?}"),
    }
    let ts = ts_of_xyz(&fixture("p1d-hcn-permuted").join("ts.xyz"));
    let short = (ts.0[..2].to_vec(), ts.1[..2].to_vec());
    assert!(matches!(read("p1d-hcn-permuted", IrcDirection::F, &short), Err(IrcEndError::AtomCount { got: 3, want: 2, .. })));
}

/// A direction whose trajectory file is not in the job directory is `Absent` (the one-direction
/// research run has no `_IRC_B_trj.xyz`).
#[test]
fn a_missing_trajectory_is_absent() {
    let ts = ts_of_property(&fixture("dft-a7ae475b"));
    assert!(matches!(read("dft-a7ae475b", IrcDirection::B, &ts), Err(IrcEndError::Absent { file: "input_IRC_B_trj.xyz" })));
}

// ───────────────────────────── G1 Part B: the reader's hardening ─────────────────────────────

/// The HCOH F trajectory's text with `edit` applied to its lines.
fn edited_trj(edit: impl FnOnce(&mut Vec<String>)) -> String {
    let text = std::fs::read_to_string(fixture("p1c-h2co-irc").join(IrcDirection::F.trj_file_name())).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    edit(&mut lines);
    lines.join("\n") + "\n"
}

fn endpoint_of_text(text: &str, ts: &Geometry) -> Result<IrcEndpoint, IrcEndError> {
    endpoint_of(&XyzFile::parse(text).unwrap(), IrcDirection::F.trj_file_name(), &ts.0, &ts.1)
}

/// F1: the endpoint needs the WHOLE file. One blank line inserted after frame 0 of the HCOH F
/// trajectory makes the tokenizer stop there, and the file is refused naming the first line it did
/// not read — never answered with frame 0. Trailing blank lines are the file's end and pass.
/// NEGATIVE CONTROL (`ctl:whole_file`): drop the `first_unread_line` check in `endpoint_of` → frame 0
/// is served as the F end → red.
#[test]
fn a_trajectory_not_read_to_its_end_is_refused() {
    let ts = ts_of_property(&fixture("p1c-h2co-irc"));
    // Frame 0 is lines 1..=6 (count, comment, four atoms); the blank goes in as line 7.
    let cut = edited_trj(|l| l.insert(6, String::new()));
    assert_eq!(XyzFile::parse(&cut).unwrap().frames_witness().len(), 1, "the tokenizer stops at the blank line");
    match endpoint_of_text(&cut, &ts) {
        Err(e @ IrcEndError::Unread { line: 8, .. }) => assert!(e.to_string().contains("line 8"), "{e}"),
        other => panic!("[ctl:whole_file] a trajectory cut after frame 0 must be refused, got {other:?}"),
    }
    // A comment-like line after the last frame is not read either.
    let tail = edited_trj(|l| l.push("end of trajectory".into()));
    assert!(matches!(endpoint_of_text(&tail, &ts), Err(IrcEndError::Unread { .. })), "[ctl:whole_file] a trailing text line");
    // Trailing blank lines are the end of the file.
    let blanks = edited_trj(|l| l.extend(["".into(), "   ".into(), "".into()]));
    assert_eq!(endpoint_of_text(&blanks, &ts).unwrap().frames, 14);
    assert_eq!(XyzFile::parse(&blanks).unwrap().first_unread_line(), None);
}

/// F2: a coordinate that is not finite is refused in any frame, before the unit witness, and in the
/// TS — a `NaN` in the last frame is never served, and a `NaN` in the first frame never reaches the
/// ratio's sort (`mo::median`, which cannot order it). NEGATIVE CONTROL (`ctl:finite`): drop the
/// two `first_non_finite` checks in `endpoint_of` → the last-frame `NaN` is served, or the
/// first-frame one panics in the sort → red.
#[test]
fn a_non_finite_coordinate_is_refused_in_any_frame_and_in_the_ts() {
    let ts = ts_of_property(&fixture("p1c-h2co-irc"));
    let frames = 14;
    // Atom 0 (C) of a frame: line 3 of frame k (6 lines per frame).
    let nan_at = |frame: usize, value: &str| edited_trj(|l| l[6 * frame + 2] = format!("  C       {value}     -0.128181      0.000068"));
    for (frame, value) in [(frames - 1, "NaN"), (0, "NaN"), (5, "inf"), (0, "-inf")] {
        match endpoint_of_text(&nan_at(frame, value), &ts) {
            Err(e @ IrcEndError::NonFinite { frame: Some(f), atom: 0, .. }) => {
                assert_eq!(f, frame);
                assert!(e.to_string().contains("not a finite number"), "{e}");
            }
            other => panic!("[ctl:finite] {value} in frame {frame} must be refused, got {other:?}"),
        }
    }
    let mut bad_ts = ts.clone();
    bad_ts.1[1][2] = f64::NAN;
    let text = std::fs::read_to_string(fixture("p1c-h2co-irc").join(IrcDirection::F.trj_file_name())).unwrap();
    assert!(matches!(endpoint_of_text(&text, &bad_ts), Err(IrcEndError::NonFinite { frame: None, atom: 1, .. })));
}

/// E10: an end equal to the TS is refused. A one-frame trajectory that IS the TS passes the unit
/// witness (ratio 1) and is refused as the TS; so is one within 1e-3 Å in every distance. A frame
/// 5e-3 Å off passes, and the real ends are far from it (max |Δd| to the TS measured 0.455–1.33 Å
/// over the six ends below). NEGATIVE CONTROL (`ctl:end_is_ts`): drop the `END_IS_TS_ANG` check in
/// `endpoint_of` → the TS is served as the F end → red.
#[test]
fn an_end_equal_to_the_ts_is_refused() {
    let ts = ts_of_property(&fixture("p1c-h2co-irc"));
    let one_frame = |xyz: &[[f64; 3]]| {
        let rows: Vec<String> = ts.0.iter().zip(xyz).map(|(e, x)| format!("{e} {:.10} {:.10} {:.10}", x[0], x[1], x[2])).collect();
        format!("{}\nthe TS\n{}\n", ts.0.len(), rows.join("\n"))
    };
    match endpoint_of_text(&one_frame(&ts.1), &ts) {
        Err(e @ IrcEndError::EndIsTs { .. }) => assert!(e.to_string().contains("the last frame is the TS"), "{e}"),
        other => panic!("[ctl:end_is_ts] a one-frame trajectory equal to the TS must be refused, got {other:?}"),
    }
    // Atom 0 moved along x: |Δd| of its pairs is at most the shift.
    let shifted = |dx: f64| {
        let mut xyz = ts.1.clone();
        xyz[0][0] += dx;
        xyz
    };
    assert!(matches!(endpoint_of_text(&one_frame(&shifted(5e-4)), &ts), Err(IrcEndError::EndIsTs { max_delta }) if max_delta <= 5e-4 + 1e-9), "[ctl:end_is_ts]");
    assert!(endpoint_of_text(&one_frame(&shifted(5e-3)), &ts).is_ok(), "5e-3 Å away is an end");
    // Every real end is far from its TS.
    for case in ["p1c-h2co-irc", "p1e-hcn-optts-irc", "dft-71eb295a"] {
        let ts = ts_of_property(&fixture(case));
        for d in [IrcDirection::F, IrcDirection::B] {
            let end = read(case, d, &ts).unwrap_or_else(|e| panic!("{case} {d:?}: {e}"));
            assert!(super::max_distance_change(&end.xyz_angstrom, &ts.1) > 0.4, "{case} {d:?}");
        }
    }
}
