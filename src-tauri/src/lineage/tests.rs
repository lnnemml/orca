//! Tests for the lineage core (ADR-031 unit L1): the canonical grammar over the shared fixture and
//! as a property, the stamp type, and every negative and green control of §3 against real
//! fixtures — the ethane C–C 1D scan (`scan-ethane-cc`), a GOAT ensemble (`goat/c6a2c1b4`), the
//! Menshutkin NEB (`neb/`, its reactant buffer and converged TS), the HCN MEP band (`neb_mep`), and
//! the saddle TS with Freq (`hess_saddle.*`). The 2D surface uses the real 10×10 Diels-Alder `.dat`
//! with synthesized point files (the repo has no 2D point files; `results.rs`'s
//! `read_scan_surface_loads_dat_and_geometries_in_order` does the same).
//!
//! The "faithful" inputs are written the way the app writes them: `orcastudio_core::emit::fmt_coord`,
//! byte-identical to `scene.ts`'s `toFixed(8).padStart(14)`, so a faithful input is off by ≤ 5e-9 Å.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{stamp_for, LineageRef, SourceStamp, SOURCE_NOTE_MAX_BYTES};
use crate::mcp::resolve::{IrcFrame, NebFrame, SourceRef};
use crate::mcp::test_db::TestDb;
use crate::parse::xyz::XyzFile;
use orcastudio_core::emit::fmt_coord;

const REFS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/lineage/lineage_refs.json"));

pub(crate) fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

// ───────────────────────────── the grammar (§2) ─────────────────────────────

/// The fixture entry's fields as a `LineageRef`.
fn expected_ref(case: &Value) -> LineageRef {
    let id = || case["id"].as_str().unwrap().to_string();
    let k = || case["k"].as_u64().unwrap() as usize;
    match case["kind"].as_str().unwrap() {
        "job" => LineageRef::Mcp(SourceRef::Job { id: id() }),
        "scan" => LineageRef::Mcp(SourceRef::Scan { id: id(), k: k() }),
        "neb" => LineageRef::Mcp(SourceRef::Neb { id: id(), frame: NebFrame::Image(k()) }),
        "neb_ts" => LineageRef::Mcp(SourceRef::Neb { id: id(), frame: NebFrame::Ts }),
        "goat" => LineageRef::Mcp(SourceRef::Goat { id: id(), k: k() }),
        "irc" => {
            let end = match case["end"].as_str().unwrap() {
                "F" => IrcFrame::F,
                "B" => IrcFrame::B,
                "TS" => IrcFrame::Ts,
                other => panic!("unknown IRC end {other}"),
            };
            LineageRef::Mcp(SourceRef::Irc { id: id(), end })
        }
        "mode" => LineageRef::Mode { id: id(), k: k(), delta_ang: case["delta_ang"].as_f64().unwrap() },
        "molecule" => LineageRef::Mcp(SourceRef::Molecule { id: id() }),
        "smiles" => LineageRef::Mcp(SourceRef::Smiles { smiles: case["smiles"].as_str().unwrap().to_string() }),
        other => panic!("unknown kind {other}"),
    }
}

/// δ from the fixture's JSON number: serde_json runs without `float_roundtrip` (`Cargo.toml`), so
/// its value may be 1 ULP off the text's; the comparison allows exactly that, nothing more.
fn same_ref(a: &LineageRef, b: &LineageRef) -> bool {
    match (a, b) {
        (LineageRef::Mode { id: i1, k: k1, delta_ang: d1 }, LineageRef::Mode { id: i2, k: k2, delta_ang: d2 }) => {
            i1 == i2 && k1 == k2 && (d1 - d2).abs() <= f64::EPSILON * d1.abs()
        }
        _ => a == b,
    }
}

/// Every canonical text in the shared fixture parses to its fields and formats back to itself.
#[test]
fn the_shared_fixture_canonical_texts_parse_and_format_back() {
    let v: Value = serde_json::from_str(REFS).unwrap();
    let cases = v["canonical"].as_array().unwrap();
    assert!(cases.len() >= 15);
    for case in cases {
        let text = case["text"].as_str().unwrap();
        let parsed = LineageRef::parse_canonical(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert!(same_ref(&parsed, &expected_ref(case)), "{text}: parsed {parsed:?}");
        assert_eq!(parsed.to_string(), text, "Display gives the canonical text back");
    }
}

/// A text that parses under the grammar but is not canonical (`scan:007`, an unsigned δ, `+0.30`,
/// an exponent) is refused by `parse_canonical`, and names the canonical form it formats as.
/// NEGATIVE CONTROL (`ctl:canonical`): drop the re-format comparison in `parse_canonical` → every
/// case here is accepted and this is red.
#[test]
fn a_non_canonical_text_is_refused_and_names_its_canonical_form() {
    let v: Value = serde_json::from_str(REFS).unwrap();
    for case in v["notCanonical"].as_array().unwrap() {
        let (text, canonical) = (case["text"].as_str().unwrap(), case["canonical"].as_str().unwrap());
        let err = LineageRef::parse_canonical(text).expect_err(&format!("[ctl:canonical] {text} must be refused"));
        assert!(err.contains(canonical), "{text}: {err}");
        assert!(LineageRef::parse_canonical(canonical).is_ok(), "{canonical}");
    }
    for text in v["invalid"].as_array().unwrap() {
        let text = text.as_str().unwrap();
        assert!(LineageRef::parse_canonical(text).is_err(), "{text} must be refused");
    }
}

/// A small deterministic generator (xorshift64*), so the property test needs no new dependency.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// The property of §2: `parse_canonical(display(r)) == r` over every kind, with δ at the edges
/// (`0.1`, `1.5`, `0.1 + 0.2`'s shortest repr, negatives, the extremes of `f64`) and over 20 000
/// random finite non-zero bit patterns, the δ compared **bit for bit**. NEGATIVE CONTROL
/// (`ctl:delta`): format δ as `{:+.6}` (the rejected alternative) → `0.1 + 0.2` no longer
/// round-trips and this is red.
#[test]
fn every_ref_round_trips_through_its_canonical_text() {
    let ids = ["a", "6ab71f69-3c2e-4d1a-9b8e-0f1e2d3c4b5a", "x_Y.z-9"];
    let ks = [0usize, 1, 7, 10, 123, usize::MAX];
    let mut deltas = vec![0.1, 1.5, 0.1 + 0.2, -0.35, -0.5, 0.3, 1e-7, -2.5e-12, 123456.789, f64::MIN_POSITIVE, f64::MAX, -f64::MAX];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    while deltas.len() < 20_000 {
        let d = f64::from_bits(rng.next());
        if d.is_finite() && d != 0.0 {
            deltas.push(d);
        }
    }
    let mut refs: Vec<LineageRef> = Vec::new();
    for id in ids {
        let id = id.to_string();
        refs.push(LineageRef::Mcp(SourceRef::Job { id: id.clone() }));
        refs.push(LineageRef::Mcp(SourceRef::Neb { id: id.clone(), frame: NebFrame::Ts }));
        refs.push(LineageRef::Mcp(SourceRef::Molecule { id: id.clone() }));
        for k in ks {
            refs.push(LineageRef::Mcp(SourceRef::Scan { id: id.clone(), k }));
            refs.push(LineageRef::Mcp(SourceRef::Neb { id: id.clone(), frame: NebFrame::Image(k) }));
            refs.push(LineageRef::Mcp(SourceRef::Goat { id: id.clone(), k }));
            refs.push(LineageRef::Mode { id: id.clone(), k, delta_ang: 0.5 });
        }
    }
    for s in ["C", "F/C=C/F", "C#N", "c1ccccc1/mode:1:+1"] {
        refs.push(LineageRef::Mcp(SourceRef::Smiles { smiles: s.into() }));
    }
    for d in &deltas {
        refs.push(LineageRef::Mode { id: "a".into(), k: 6, delta_ang: *d });
    }
    for r in &refs {
        let text = r.to_string();
        let back = LineageRef::parse_canonical(&text).unwrap_or_else(|e| panic!("[ctl:delta] {text}: {e}"));
        assert_eq!(&back, r, "{text}");
        if let (LineageRef::Mode { delta_ang: a, .. }, LineageRef::Mode { delta_ang: b, .. }) = (&back, r) {
            assert_eq!(a.to_bits(), b.to_bits(), "[ctl:delta] {text}: δ bit for bit");
        }
    }
    assert_eq!(LineageRef::Mode { id: "a".into(), k: 6, delta_ang: 0.1 + 0.2 }.to_string(), "job:a/mode:6:+0.30000000000000004");
    assert_eq!(LineageRef::Mode { id: "a".into(), k: 6, delta_ang: -0.35 }.to_string(), "job:a/mode:6:-0.35");
    assert_eq!(LineageRef::Mode { id: "a".into(), k: 6, delta_ang: 1e-7 }.to_string(), "job:a/mode:6:+0.0000001", "no exponent");
}

/// `source_job_id = f(source_ref)`: the id for every job kind, `None` for a molecule or a SMILES.
#[test]
fn the_source_job_id_is_a_function_of_the_ref() {
    for text in ["job:j", "job:j/scan:1", "job:j/neb:2", "job:j/neb:ts", "job:j/goat:0", "job:j/mode:6:+0.5"] {
        assert_eq!(LineageRef::parse_canonical(text).unwrap().source_job_id(), Some("j"), "{text}");
    }
    for text in ["molecule:j", "smiles:CC"] {
        assert_eq!(LineageRef::parse_canonical(text).unwrap().source_job_id(), None, "{text}");
    }
}

/// `SourceStamp::recorded` derives `source_job_id` from the ref and refuses, as an internal error,
/// a ref whose text does not round-trip: a δ that is NaN or 0 formats as a text `parse_canonical`
/// refuses, and an id with a `/` parses back as another ref. NEGATIVE CONTROL (`ctl:assert`): skip
/// the round-trip in `recorded` → these come back Recorded and this is red.
#[test]
fn a_recorded_stamp_asserts_the_canonical_round_trip() {
    let r = LineageRef::parse_canonical("job:j/goat:1").unwrap();
    assert_eq!(
        SourceStamp::recorded(&r).unwrap(),
        SourceStamp::Recorded { source_ref: "job:j/goat:1".into(), source_job_id: Some("j".into()) }
    );
    let m = LineageRef::Mcp(SourceRef::Molecule { id: "m".into() });
    assert_eq!(SourceStamp::recorded(&m).unwrap(), SourceStamp::Recorded { source_ref: "molecule:m".into(), source_job_id: None });
    for bad in [
        LineageRef::Mode { id: "j".into(), k: 6, delta_ang: f64::NAN },
        LineageRef::Mode { id: "j".into(), k: 6, delta_ang: 0.0 },
        LineageRef::Mcp(SourceRef::Job { id: "a/scan:1".into() }),
        LineageRef::Mcp(SourceRef::Job { id: "a b".into() }),
    ] {
        let e = SourceStamp::recorded(&bad).expect_err(&format!("[ctl:assert] {bad:?}"));
        assert!(matches!(e, crate::error::AppError::Internal(_)), "{e:?}");
    }
}

/// A note longer than 500 bytes is cut at a char boundary (here inside a 2-byte Cyrillic letter),
/// ends in `…`, and is at most 500 bytes; a short note is kept whole.
#[test]
fn an_unrecorded_note_is_cut_to_500_bytes_at_a_char_boundary() {
    let long = "ж".repeat(400); // 800 bytes
    let SourceStamp::Unrecorded { note } = SourceStamp::unrecorded(long) else { panic!() };
    assert!(note.len() <= SOURCE_NOTE_MAX_BYTES, "{}", note.len());
    assert!(note.ends_with('…') && note.len() > SOURCE_NOTE_MAX_BYTES - 8);
    let SourceStamp::Unrecorded { note } = SourceStamp::unrecorded("short") else { panic!() };
    assert_eq!(note, "short");
    let exact = "a".repeat(SOURCE_NOTE_MAX_BYTES);
    assert_eq!(SourceStamp::unrecorded(exact.clone()), SourceStamp::Unrecorded { note: exact });
}

// ───────────────────────────── the check (§3) ─────────────────────────────

/// One job row with a job dir and, optionally, its stored results.
pub(crate) fn job(db: &TestDb, id: &str, status: &str, input: &str, results: Option<Value>) -> PathBuf {
    let dir = db.dir.join("jobs").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    db.conn
        .execute(
            "INSERT INTO jobs (id, title, input_content, status, job_dir) VALUES (?1, 't', ?2, ?3, ?4)",
            rusqlite::params![id, input, status, dir.to_str().unwrap()],
        )
        .unwrap();
    if let Some(r) = results {
        db.conn
            .execute("INSERT INTO results (job_id, data_json, parser_version) VALUES (?1, ?2, 1)", rusqlite::params![id, r.to_string()])
            .unwrap();
    }
    dir
}

pub(crate) fn results(final_geometry: &Geometry, extra: Value) -> Value {
    let mut v = json!({
        "parser_version": 1,
        "charges": [],
        "final_geometry": { "elements": final_geometry.0, "xyz_angstrom": final_geometry.1 },
        "unknown_blocks": [],
        "converged": null,
    });
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

pub(crate) fn copy_files(from: &Path, to: &Path) {
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_file() {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

pub(crate) type Geometry = (Vec<String>, Vec<[f64; 3]>);

pub(crate) fn first_frame(path: &Path) -> Geometry {
    XyzFile::from_path(path).unwrap().first_frame().unwrap()
}

pub(crate) fn frames(path: &Path) -> Vec<Geometry> {
    XyzFile::from_path(path).unwrap().frames_witness().into_iter().map(|(e, x, _)| (e, x)).collect()
}

/// An input the way the app writes one: `header`, then the scene emitter's block (`fmt_coord`,
/// `toFixed(8).padStart(14)`, the element `padEnd(2)`).
pub(crate) fn input_of(header: &str, g: &Geometry) -> String {
    let rows: Vec<String> =
        g.0.iter().zip(&g.1).map(|(e, x)| format!("{e:<2}{}{}{}", fmt_coord(x[0]), fmt_coord(x[1]), fmt_coord(x[2]))).collect();
    format!("{header}* xyz 0 1\n{}\n*\n", rows.join("\n"))
}

const OPTTS: &str = "! r2SCAN-3c OptTS Freq TightSCF\n%maxcore 2000\n";

fn stamp(db: &TestDb, claimed: &str, input: &str) -> SourceStamp {
    stamp_for(&db.conn, &LineageRef::parse_canonical(claimed).unwrap(), input).unwrap()
}

fn assert_recorded(s: &SourceStamp, claimed: &str, id: &str) {
    assert_eq!(s, &SourceStamp::Recorded { source_ref: claimed.into(), source_job_id: Some(id.into()) }, "{claimed}");
}

/// The note of an Unrecorded stamp, which must contain every one of `needles`.
fn assert_unrecorded(s: &SourceStamp, needles: &[&str]) -> String {
    match s {
        SourceStamp::Unrecorded { note } => {
            for n in needles {
                assert!(note.contains(n), "note {note:?} lacks {n:?}");
            }
            note.clone()
        }
        other => panic!("expected Unrecorded containing {needles:?}, got {other:?}"),
    }
}

/// The real ethane C–C scan as a stored 1D scan job: its six point files, and its profile through
/// the real reader (`RelaxScan::from_path` → `verify`), as `results.scan`.
pub(crate) fn scan_1d_job(db: &TestDb, id: &str) -> PathBuf {
    let src = fixtures().join("scan-ethane-cc");
    let input = std::fs::read_to_string(src.join("input.inp")).unwrap();
    let spec = crate::parse::relaxscan::parse_scan_spec(&input).unwrap();
    let v = crate::parse::relaxscan::RelaxScan::from_path(&src).unwrap().unwrap().verify(&spec).unwrap();
    let points: Vec<Value> = v
        .points()
        .iter()
        .map(|p| json!({ "coordinate": p.coordinate, "energy_act_eh": p.energy_act_eh, "energy_scf_eh": p.energy_scf_eh }))
        .collect();
    let scan = json!({ "kind": "B", "atoms": [0, 1], "coordinate_unit": "Å", "points": points });
    let last = first_frame(&src.join("input.006.xyz"));
    let dir = job(db, id, "parsed", &input, Some(results(&last, json!({ "scan": scan }))));
    copy_files(&src, &dir);
    dir
}

/// The 1D scan (§3, "scan profile"). GREEN: point k's file, emitted faithfully, is Recorded as
/// `scan:<k>`. NEGATIVE CONTROLS on the same real fixture, each red:
/// - `geometries[k+1]` (and `k−1`) with the ref `scan:<k>` — the off-by-one frame;
/// - the faithful input in Bohr (×1.8897261), the Å/Bohr slip of rule #11;
/// - two atoms of different elements swapped (C↔H), two H swapped (same elements, moved), one row
///   dropped (rule #9: atom order and count);
/// - an `* xyzfile` input; an index past the end; a source job that failed; a missing job.
#[test]
fn a_1d_scan_point_is_recorded_only_for_its_own_frame() {
    let db = TestDb::new("lineage-scan1d");
    let dir = scan_1d_job(&db, "scan1d");
    let point = |k: usize| first_frame(&dir.join(format!("input.{:03}.xyz", k + 1)));

    for k in [0, 3, 5] {
        let claimed = format!("job:scan1d/scan:{k}");
        assert_recorded(&stamp(&db, &claimed, &input_of(OPTTS, &point(k))), &claimed, "scan1d");
    }
    // k ± 1: the adjacent frames differ by ~0.1 Å on the scanned carbons.
    let n = assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &input_of(OPTTS, &point(4))), &["lies", "job:scan1d/scan:3"]);
    assert!(n.starts_with("atom 0 (C)"), "{n}");
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &input_of(OPTTS, &point(2))), &["lies"]);

    // Bohr: every coordinate × 1.8897261 (Å → Bohr) — a ~0.7 Å offset on atom 0, loudly.
    let mut bohr = point(3);
    bohr.1.iter_mut().for_each(|x| x.iter_mut().for_each(|c| *c *= 1.889_726_1));
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &input_of(OPTTS, &bohr)), &["atom 0 (C) lies"]);

    // Atom order: C0↔H2 is an element mismatch; H2↔H3 keeps the elements but moves the atoms.
    let mut swapped = point(3);
    swapped.0.swap(0, 2);
    swapped.1.swap(0, 2);
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &input_of(OPTTS, &swapped)), &["atom 0 is H in the input, C in"]);
    let mut hh = point(3);
    hh.1.swap(2, 3);
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &input_of(OPTTS, &hh)), &["atom 2 (H) lies"]);
    let mut dropped = point(3);
    dropped.0.pop();
    dropped.1.pop();
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &input_of(OPTTS, &dropped)), &["the input has 7 atoms", "has 8"]);

    // An `* xyzfile` input has no block to compare.
    let xyzfile = format!("{OPTTS}* xyzfile 0 1 seed.xyz\n");
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &xyzfile), &["no readable `* xyz` block"]);
    // Past the end, a failed source, a missing source.
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:6", &input_of(OPTTS, &point(5))), &["does not resolve", "0..6, not 6"]);
    db.conn.execute("UPDATE jobs SET status = 'failed' WHERE id = 'scan1d'", []).unwrap();
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &input_of(OPTTS, &point(3))), &["source job `scan1d` did not end in success (`failed`)"]);
    assert_unrecorded(&stamp(&db, "job:nope/scan:3", &input_of(OPTTS, &point(3))), &["the source `job:nope/scan:3` does not resolve"]);
}

/// The real 10×10 Diels-Alder `.dat` with synthesized point files: row r (1-based) holds four carbons
/// whose two "forming bonds" are the row's own `c1` and `c2`, so every row's geometry is distinct.
pub(crate) fn surface_2d_job(db: &TestDb, id: &str) -> (PathBuf, Vec<Geometry>) {
    let dat = std::fs::read_to_string(fixtures().join("scan_2d_diels_alder.relaxscanact.dat")).unwrap();
    let input = "! XTB Opt\n%geom\n  Scan\n    B 0 1 = 3.446, 1.5, 10\n    B 2 3 = 3.4, 1.5, 10\n  end\nend\n\
                 * xyz 0 1\nC 0.0 0.0 0.0\nC 3.446 0.0 0.0\nC 0.0 2.5 0.0\nC 3.4 2.5 0.0\n*\n";
    // A 2D scan stores no results row (measured, `wiki/orca/scan.md`).
    let dir = job(db, id, "completed", input, None);
    std::fs::write(dir.join("input.relaxscanact.dat"), &dat).unwrap();
    let mut geometries = Vec::new();
    for (i, line) in dat.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        let t: Vec<f64> = line.split_whitespace().map(|s| s.parse().unwrap()).collect();
        let g: Geometry = (vec!["C".into(); 4], vec![[0.0, 0.0, 0.0], [t[0], 0.0, 0.0], [0.0, 2.5, 0.0], [t[1], 2.5, 0.0]]);
        let rows: Vec<String> = g.1.iter().map(|x| format!("C {:.8} {:.8} {:.8}", x[0], x[1], x[2])).collect();
        std::fs::write(dir.join(format!("input.{:03}.xyz", i + 1)), format!("4\nrow {}\n{}\n", i + 1, rows.join("\n"))).unwrap();
        geometries.push(g);
    }
    assert_eq!(geometries.len(), 100);
    (dir, geometries)
}

/// The 2D node (§3, F2). GREEN: node row r is `scan:<r-1>` and is Recorded, read through the
/// fallback (there is no `results.scan`). NEGATIVE CONTROL: row ± 1 → red.
#[test]
fn a_2d_surface_node_is_recorded_through_the_fallback() {
    let db = TestDb::new("lineage-scan2d");
    let (_dir, g) = surface_2d_job(&db, "surf");
    for row in [1usize, 46, 100] {
        let claimed = format!("job:surf/scan:{}", row - 1);
        assert_recorded(&stamp(&db, &claimed, &input_of(OPTTS, &g[row - 1])), &claimed, "surf");
    }
    let row = 46usize;
    for other in [row - 1, row + 1] {
        assert_unrecorded(&stamp(&db, "job:surf/scan:45", &input_of(OPTTS, &g[other - 1])), &["lies", "job:surf/scan:45"]);
    }
}

/// The GOAT re-opt (§3). GREEN: member k is Recorded as `goat:<k>`. NEGATIVE CONTROL: member ± 1 →
/// red. The real ensemble of `goat/c6a2c1b4` (two members), with its real input.
#[test]
fn a_goat_member_is_recorded_only_for_its_own_member() {
    let db = TestDb::new("lineage-goat");
    let src = fixtures().join("goat/c6a2c1b4");
    let dir = job(&db, "goat", "completed", &std::fs::read_to_string(src.join("input.inp")).unwrap(), None);
    copy_files(&src, &dir);
    let members = frames(&dir.join("input.finalensemble.xyz"));
    assert_eq!(members.len(), 2);
    let header = "! r2SCAN-3c Opt TightSCF\n";
    for k in 0..2 {
        let claimed = format!("job:goat/goat:{k}");
        assert_recorded(&stamp(&db, &claimed, &input_of(header, &members[k])), &claimed, "goat");
    }
    assert_unrecorded(&stamp(&db, "job:goat/goat:0", &input_of(header, &members[1])), &["lies", "job:goat/goat:0"]);
    assert_unrecorded(&stamp(&db, "job:goat/goat:1", &input_of(header, &members[0])), &["lies"]);
}

/// The reactant block of the real NEB input (`neb/input.inp`), as the reactant job's final geometry.
pub(crate) fn neb_reactant() -> (String, Geometry) {
    let input = std::fs::read_to_string(fixtures().join("neb/input.inp")).unwrap();
    let block = crate::mcp::assemble::read_coordinate_block(&input).unwrap();
    let g = (block.rows.iter().map(|(e, _)| e.clone()).collect(), block.rows.iter().map(|(_, x)| *x).collect());
    (input, g)
}

/// The NEB writer (§3, D3): `create_neb_job` claims `job:<reactant>` and compares the reactant
/// buffer with the reactant's `final_geometry`. GREEN: the real Menshutkin NEB-TS input, whose `* xyz`
/// block is the reactant. NEGATIVE CONTROL: the buffer with one atom moved by 1e-3 Å → red. Also the
/// converged TS (`neb:ts`, the real `_NEB-TS_converged.xyz`) and an MEP image (`neb:<k>`, the real
/// HCN band), each with its own ± control.
#[test]
fn a_neb_reactant_ts_and_image_are_recorded_only_when_the_coordinates_match() {
    let db = TestDb::new("lineage-neb");
    let (neb_input, reactant) = neb_reactant();
    job(&db, "react", "parsed", &input_of("! r2SCAN-3c Opt\n", &reactant), Some(results(&reactant, json!({}))));
    assert_recorded(&stamp(&db, "job:react", &neb_input), "job:react", "react");
    let mut moved = reactant.clone();
    moved.1[9][2] += 1e-3; // the iodine, by 1e-3 Å
    let n = assert_unrecorded(&stamp(&db, "job:react", &input_of("! r2SCAN-3c NEB-TS\n", &moved)), &["atom 9 (I) lies 1.0e-3 Å from `job:react`"]);
    assert!(!n.is_empty());

    // neb:ts — the converged TS geometry stored on the NEB job.
    let ts = first_frame(&fixtures().join("neb/input_NEB-TS_converged.xyz"));
    let neb = json!({ "neb": { "iterations": [], "mep": [], "final_barrier_eh": null,
        "ts_geometry": { "elements": ts.0, "xyz_angstrom": ts.1 }, "ts_energy_eh": null } });
    job(&db, "neb", "parsed", &neb_input, Some(results(&reactant, neb)));
    assert_recorded(&stamp(&db, "job:neb/neb:ts", &input_of(OPTTS, &ts)), "job:neb/neb:ts", "neb");
    assert_unrecorded(&stamp(&db, "job:neb/neb:ts", &neb_input), &["lies", "job:neb/neb:ts"]);

    // neb:<k> — the real HCN MEP band (10 images).
    let band = frames(&fixtures().join("neb_mep/input_MEP_trj.xyz"));
    let hcn = "! XTB NEB\n* xyz 0 1\nC 0 0 0\nN 1.1 0 0\nH -1.0 0 0\n*\n";
    let neb_hcn = json!({ "neb": { "iterations": [], "mep": [], "final_barrier_eh": null,
        "ts_geometry": { "elements": band[0].0, "xyz_angstrom": band[0].1 }, "ts_energy_eh": null } });
    let dir = job(&db, "hcn", "parsed", hcn, Some(results(&band[0], neb_hcn)));
    copy_files(&fixtures().join("neb_mep"), &dir);
    assert_recorded(&stamp(&db, "job:hcn/neb:4", &input_of(OPTTS, &band[4])), "job:hcn/neb:4", "hcn");
    assert_unrecorded(&stamp(&db, "job:hcn/neb:4", &input_of(OPTTS, &band[5])), &["lies"]);
    assert_unrecorded(&stamp(&db, "job:hcn/neb:4", &input_of(OPTTS, &band[3])), &["lies"]);
}

/// The saddle TS with Freq (19 atoms, one imaginary mode at `.hess` column 6, −33.66 cm⁻¹), stored as
/// `results.rs` stores it: `final_geometry` and the verified `.hess` frequencies.
pub(crate) fn saddle_job(db: &TestDb, id: &str, header: &str) -> (Geometry, crate::results::FrequenciesJson) {
    use crate::mcp::tools::mode_tests::{saddle_frequencies, saddle_geometry};
    let g = saddle_geometry();
    let geom: Geometry = (g.elements.clone(), g.xyz_angstrom.clone());
    let f = saddle_frequencies();
    job(db, id, "parsed", &input_of(header, &geom), Some(results(&geom, json!({ "frequencies": f }))));
    (geom, f)
}

/// The TypeScript side's displacement, ported line for line from `modeFrameCoords`
/// (`src/spectrum/mode.ts`): `x + (A / vmax) · sin(2π·phase) · v`, `vmax = maxAtomicNorm` (`Math.hypot`),
/// with `v` read off the row-major matrix as `modeDisplacements` reads it. `displaceAlongImaginaryMode`
/// calls it at phase 0.25 (forward) and 0.75 (backward). Independent of `lineage::mode_displaced`.
pub(crate) fn ts_side_frame(base: &Geometry, f: &crate::results::FrequenciesJson, k: usize, amplitude: f64, phase: f64) -> Geometry {
    let n = f.n_modes;
    let disp: Vec<[f64; 3]> = (0..base.0.len()).map(|a| [0, 1, 2].map(|c| f.normal_modes[(3 * a + c) * n + k])).collect();
    let vmax = disp.iter().map(|v| v[0].hypot(v[1]).hypot(v[2])).fold(0.0, f64::max);
    let s = (amplitude / vmax) * (2.0 * PI * phase).sin();
    (base.0.clone(), base.1.iter().zip(&disp).map(|(p, d)| [p[0] + s * d[0], p[1] + s * d[1], p[2] + s * d[2]]).collect())
}

/// The mode writer (§3, F1). GREEN: the forward child (`+δ`, phase ¼) and the backward child (`−δ`,
/// phase ¾) of the real saddle, both Recorded. NEGATIVE CONTROLS, each red: another mode (`k+1` = 7, a
/// real vibration; `k−1` = 5, a trans/rot zero, refused by `mode_column`), the opposite sign, δ × 1.001,
/// a `UseSym` TS job (outside the measured `.hess` frame), and a TS job with no frequencies.
#[test]
fn a_mode_displacement_is_recomputed_and_recorded_only_when_it_matches() {
    let db = TestDb::new("lineage-mode");
    let (base, f) = saddle_job(&db, "ts", OPTTS);
    let delta = 0.5;
    let forward = input_of("! r2SCAN-3c Opt\n", &ts_side_frame(&base, &f, 6, delta, 0.25));
    let backward = input_of("! r2SCAN-3c Opt\n", &ts_side_frame(&base, &f, 6, delta, 0.75));
    assert_recorded(&stamp(&db, "job:ts/mode:6:+0.5", &forward), "job:ts/mode:6:+0.5", "ts");
    assert_recorded(&stamp(&db, "job:ts/mode:6:-0.5", &backward), "job:ts/mode:6:-0.5", "ts");

    // Another mode: 7 is a vibration (coordinates differ); 5 is a zero mode (refused by name).
    let other = input_of("! r2SCAN-3c Opt\n", &ts_side_frame(&base, &f, 7, delta, 0.25));
    assert_unrecorded(&stamp(&db, "job:ts/mode:6:+0.5", &other), &["lies", "job:ts/mode:6:+0.5"]);
    assert_unrecorded(&stamp(&db, "job:ts/mode:7:+0.5", &forward), &["lies", "job:ts/mode:7:+0.5"]);
    assert_unrecorded(&stamp(&db, "job:ts/mode:5:+0.5", &forward), &["frequency 0"]);
    // The opposite sign, both ways.
    assert_unrecorded(&stamp(&db, "job:ts/mode:6:+0.5", &backward), &["lies"]);
    assert_unrecorded(&stamp(&db, "job:ts/mode:6:-0.5", &forward), &["lies"]);
    // δ × 1.001: every atom moves 0.1 % further (the busiest 5e-4 Å; atom 0, the first reported, 1.4e-4 Å).
    assert_unrecorded(&stamp(&db, "job:ts/mode:6:+0.5005", &forward), &["lies"]);
    // The undisplaced TS itself is not the child.
    assert_unrecorded(&stamp(&db, "job:ts/mode:6:+0.5", &input_of(OPTTS, &base)), &["lies"]);

    // Outside the measured .hess frame, and no frequencies at all.
    saddle_job(&db, "ts-sym", "! r2SCAN-3c OptTS Freq UseSym\n");
    let sym = assert_unrecorded(&stamp(&db, "job:ts-sym/mode:6:+0.5", &forward), &["UseSym"]);
    assert!(sym.contains("job:ts-sym/mode:6:+0.5"), "{sym}");
    job(&db, "ts-nofreq", "parsed", &input_of(OPTTS, &base), Some(results(&base, json!({}))));
    assert_unrecorded(&stamp(&db, "job:ts-nofreq/mode:6:+0.5", &forward), &["no normal modes"]);
}

/// A SMILES source has no stored structure to check, so it is never Recorded by `stamp_for`.
#[test]
fn a_smiles_claim_is_unrecorded_with_its_reason() {
    let db = TestDb::new("lineage-smiles");
    let s = stamp(&db, "smiles:O", "! SP\n* xyz 0 1\nO 0 0 0\nH 0 0.76 0.59\nH 0 -0.76 0.59\n*\n");
    assert_unrecorded(&s, &["SMILES", "cannot be checked"]);
}

/// A NaN in the **source** (a stored point file whose row reads `C NaN …`; the xyz reader accepts the
/// token) is never Recorded, whatever the input: lineage's own finite pre-check refuses it by name
/// ("not a finite number"), and the shared comparison would refuse it too (`assemble_tests::
/// the_shared_comparison_treats_nan_as_a_mismatch`). A NaN in the **input** is refused by the strict
/// `* xyz` reader. NEGATIVE CONTROLS: drop the pre-check (`ctl:nan_precheck`) → the note is the seam's
/// "lies NaN Å" and the first assertion is red; drop it **and** the seam's NaN handling → Recorded, red.
#[test]
fn a_nan_coordinate_in_the_source_or_the_input_is_never_recorded() {
    let db = TestDb::new("lineage-nan");
    let dir = scan_1d_job(&db, "scan1d");
    let point = first_frame(&dir.join("input.004.xyz"));
    let text = std::fs::read_to_string(dir.join("input.004.xyz")).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    // Only atom 0's x becomes NaN; y and z stay, so nothing but the NaN differs from the faithful input.
    let t: Vec<&str> = lines[2].split_whitespace().collect();
    lines[2] = format!("  {} NaN {} {}", t[0], t[2], t[3]);
    std::fs::write(dir.join("input.004.xyz"), lines.join("\n") + "\n").unwrap();
    let source = first_frame(&dir.join("input.004.xyz"));
    assert!(source.1[0][0].is_nan(), "the xyz reader takes the NaN token: {:?}", source.1[0]);
    // Any finite input: the faithful one (the file before the NaN) and another frame.
    for input in [input_of(OPTTS, &point), input_of(OPTTS, &first_frame(&dir.join("input.003.xyz")))] {
        assert_unrecorded(&stamp(&db, "job:scan1d/scan:3", &input), &["atom 0 of `job:scan1d/scan:3` has a coordinate that is not a finite number"]);
    }
    let mut rows: Vec<String> = input_of(OPTTS, &first_frame(&dir.join("input.003.xyz"))).lines().map(str::to_string).collect();
    let at = rows.iter().position(|l| l.starts_with("* xyz")).unwrap() + 1;
    rows[at] = "C           NaN    0.00000000    0.80000000".into();
    assert_unrecorded(&stamp(&db, "job:scan1d/scan:2", &(rows.join("\n") + "\n")), &["no readable `* xyz` block"]);
}

/// The tolerance is pinned at its value, 1e-6 Å (§3): one atom of the faithful reactant buffer moved
/// by +2e-6 Å is Unrecorded, by +5e-7 Å Recorded (the real Menshutkin NEB reactant). NEGATIVE
/// CONTROL (`ctl:tolerance`): `COORD_TOLERANCE_ANG = 1e-5` → the 2e-6 case is Recorded, red.
#[test]
fn the_tolerance_is_one_microangstrom() {
    let db = TestDb::new("lineage-tol");
    let (_, reactant) = neb_reactant();
    job(&db, "react", "parsed", &input_of("! r2SCAN-3c Opt\n", &reactant), Some(results(&reactant, json!({}))));
    let moved = |d: f64| {
        let mut g = reactant.clone();
        g.1[4][0] += d;
        input_of("! r2SCAN-3c NEB-TS\n", &g)
    };
    assert_unrecorded(&stamp(&db, "job:react", &moved(2e-6)), &["atom 4 (H) lies 2.0e-6 Å"]);
    assert_unrecorded(&stamp(&db, "job:react", &moved(-2e-6)), &["atom 4 (H) lies 2.0e-6 Å"]);
    assert_recorded(&stamp(&db, "job:react", &moved(5e-7)), "job:react", "react");
    assert_recorded(&stamp(&db, "job:react", &moved(-5e-7)), "job:react", "react");
}

/// The mode resolver requires the `.hess` element sequence to equal `final_geometry`'s (as `get_mode`
/// does): the saddle with two atoms of its stored frequencies' element list swapped (C0 ↔ O5) is
/// Unrecorded by name, though the displaced coordinates themselves would match. NEGATIVE CONTROL
/// (`ctl:hess_elements`): drop the check → Recorded, red.
#[test]
fn a_mode_whose_hess_elements_differ_from_the_final_geometry_is_unrecorded() {
    use crate::mcp::tools::mode_tests::{saddle_frequencies, saddle_geometry};
    let db = TestDb::new("lineage-hess-el");
    let g = saddle_geometry();
    let base: Geometry = (g.elements.clone(), g.xyz_angstrom.clone());
    let f = saddle_frequencies();
    let mut permuted = f.clone();
    assert_eq!((permuted.elements[0].as_str(), permuted.elements[5].as_str()), ("C", "O"));
    permuted.elements.swap(0, 5);
    job(&db, "ts", "parsed", &input_of(OPTTS, &base), Some(results(&base, json!({ "frequencies": permuted }))));
    let forward = input_of("! r2SCAN-3c Opt\n", &ts_side_frame(&base, &f, 6, 0.5, 0.25));
    assert_unrecorded(&stamp(&db, "job:ts/mode:6:+0.5", &forward), &["not the same atom sequence"]);
}
