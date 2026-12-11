//! Tests for the lineage **writers** (ADR-031 unit L3 Part A): `create_optts_job` with its
//! [`SourceFrame`], `create_reopt_job`, `create_neb_job` (through their `_conn` cores, which the
//! Tauri commands call under `db.lock()`), the MCP stamp ([`mcp_source_stamp`]), and the two
//! structural pins carried from L2 (an empty note is refused at the write boundary; every write of
//! the three columns is one of the known writers).
//!
//! **Each Recorded case reproduces the panel's own seed convention**, reading the seed through the
//! same Rust reader the panel's command calls, and passing the frame the ADR's §4 says the panel
//! passes:
//! - scan profile (`ScanProfilePanel.tsx`): `seed = geometries[tsIndex]` from `read_scan_geometries`,
//!   `tsIndex = maxIndex(points)` (the first strict maximum) → `{scan, k: tsIndex}`;
//! - 2D node (`ScanSurface2dPanel.tsx`): `row = nodeRow(i1, i2)` (1-based point file), `seed =
//!   geometries[row - 1]` from `read_scan_surface` → `{scan, k: row - 1}`;
//! - NEB band (`NebBandPanel.tsx`): `seed = neb.ts_geometry` from `read_job_results` → `{neb_ts}`;
//! - Connectivity (`ConnectivityPanel.tsx` + `scene/connectivity.ts`): `imagIdx =
//!   frequencies_cm.findIndex(v < 0)`, the TS's `final_geometry` displaced at phase ¼ (child 0,
//!   forward) and ¾ (child 1, backward) → `{mode, k: imagIdx, delta_ang: +δ}` / `−δ`;
//! - re-opt (`JobDetailScreen.tsx`): `conf.index` is the member's file position in
//!   `read_job_ensemble`'s text → `create_reopt_job(sourceConformerIndex: conf.index)`;
//! - NEB from New Job (`NewJobScreen.tsx`): the reactant's `final_geometry` in the input's one
//!   `* xyz` block (`buildNebInput`), the product in `product.xyz` → `job:<reactant>`.
//!
//! The inputs are emitted as the app emits them (`input_of`: `fmt_coord`, `toFixed(8)`).

use serde_json::json;

use super::tests::{
    copy_files, first_frame, fixtures, frames, input_of, job, neb_reactant, results, saddle_job, scan_1d_job,
    surface_2d_job, ts_side_frame, Geometry,
};
use super::{mcp_source_stamp, SourceFrame, SourceStamp};
use crate::commands::jobs::{
    create_job_with_source_conn, create_neb_job_conn, create_optts_job_conn, create_reopt_job_conn, get_job_conn,
};
use crate::error::AppError;
use crate::mcp::test_db::TestDb;
use crate::models::job::Job;
use orcastudio_core::emit::fmt_coord;

/// `buildOptTSInput`'s header: the source's level, `OptTS Freq TightSCF`, `%maxcore`, then the
/// injected `%geom Calc_Hess true end`.
const OPTTS_CHILD: &str = "! r2SCAN-3c OptTS Freq TightSCF\n%maxcore 2000\n%geom Calc_Hess true end\n";
/// `buildReoptInput`'s header (a Connectivity child or a DFT re-opt).
const OPT_CHILD: &str = "! r2SCAN-3c Opt\n%maxcore 2000\n";

fn jobs(db: &TestDb) -> i64 {
    db.conn.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0)).unwrap()
}

/// The three columns as stored.
fn stored(db: &TestDb, id: &str) -> (Option<String>, Option<String>, Option<String>) {
    db.conn
        .query_row("SELECT source_ref, source_job_id, source_note FROM jobs WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap()
}

/// The returned `Job` is Recorded as `want_ref` with id `want_id`, and carries exactly what is stored.
fn assert_recorded(db: &TestDb, j: &Job, want_ref: &str, want_id: &str) {
    let got = (j.source_ref.clone(), j.source_job_id.clone(), j.source_note.clone());
    assert_eq!(got, (Some(want_ref.to_string()), Some(want_id.to_string()), None), "job {}: {got:?}", j.title);
    assert_eq!(stored(db, &j.id), got, "the returned Job carries the stored stamp");
}

/// The returned `Job` is Unrecorded (the job exists, D4) with a note holding every needle; the note.
fn assert_unrecorded(db: &TestDb, j: &Job, needles: &[&str]) -> String {
    let got = (j.source_ref.clone(), j.source_job_id.clone(), j.source_note.clone());
    assert_eq!(stored(db, &j.id), got, "the returned Job carries the stored stamp");
    let note = match got {
        (None, None, Some(note)) => note,
        other => panic!("job {}: expected Unrecorded containing {needles:?}, got {other:?}", j.title),
    };
    for n in needles {
        assert!(note.contains(n), "note {note:?} lacks {n:?}");
    }
    note
}

fn geometry(elements: &[String], xyz: &[[f64; 3]]) -> Geometry {
    (elements.to_vec(), xyz.to_vec())
}

/// `input` with the rows of its (one) `* xyz` block replaced by `g`, emitted as the scene emitter
/// writes them — the user-editable buffer with some atoms moved.
fn with_block(input: &str, g: &Geometry) -> String {
    let block = crate::mcp::assemble::read_coordinate_block(input).unwrap();
    let lines: Vec<&str> = input.lines().collect();
    let rows: Vec<String> =
        g.0.iter().zip(&g.1).map(|(e, x)| format!("{e:<2}{}{}{}", fmt_coord(x[0]), fmt_coord(x[1]), fmt_coord(x[2]))).collect();
    let mut out: Vec<String> = lines[..=block.header_line].iter().map(|l| l.to_string()).collect();
    out.extend(rows);
    out.extend(lines[block.closer_line..].iter().map(|l| l.to_string()));
    out.join("\n") + "\n"
}

// ─────────────────────────── create_optts_job: the four panels ───────────────────────────

/// The scan profile's "Refine with OptTS" (§4): the seed is `geometries[tsIndex]`, read through
/// `read_scan_geometries` (the panel's command), with `tsIndex` the panel's `maxIndex`; the frame is
/// `{scan, k: tsIndex}` — the same 0-based index. GREEN: Recorded as `job:scan1d/scan:<tsIndex>`.
/// NEGATIVE CONTROLS (each still creates the job, D4): the frame of the label the panel shows ("point
/// k+1") → Unrecorded; the seed of the next point under the right frame → Unrecorded.
#[test]
fn the_scan_profile_refine_is_recorded_for_the_panels_seed() {
    let db = TestDb::new("l3-scan1d");
    let dir = scan_1d_job(&db, "scan1d");
    let geometries = crate::results::read_scan_geometries(&db.conn, "scan1d", dir.to_str()).unwrap().unwrap();
    let points = crate::results::read_job_results(&db.conn, "scan1d").unwrap().unwrap().scan.unwrap().points;
    // `maxIndex(points, "act")`: the first strict maximum of E_act.
    let ts_index = (0..points.len()).fold(0, |mi, i| if points[i].energy_act_eh > points[mi].energy_act_eh { i } else { mi });
    let seed = |k: usize| geometry(&geometries[k].elements, &geometries[k].xyz_angstrom);
    let n = geometries.len();
    assert_eq!(n, 6);

    let child = create_optts_job_conn(&db.conn, "OptTS", &input_of(OPTTS_CHILD, &seed(ts_index)), "scan1d", &SourceFrame::Scan { k: ts_index }).unwrap();
    assert_recorded(&db, &child, &format!("job:scan1d/scan:{ts_index}"), "scan1d");
    // Every point, the same convention.
    for k in 0..n {
        let j = create_optts_job_conn(&db.conn, "OptTS", &input_of(OPTTS_CHILD, &seed(k)), "scan1d", &SourceFrame::Scan { k }).unwrap();
        assert_recorded(&db, &j, &format!("job:scan1d/scan:{k}"), "scan1d");
    }

    // The 1-based label as the frame: `scan:<k+1>` names the next point file (or none).
    let before = jobs(&db);
    for k in [ts_index, 2] {
        let j = create_optts_job_conn(&db.conn, "OptTS", &input_of(OPTTS_CHILD, &seed(k)), "scan1d", &SourceFrame::Scan { k: k + 1 }).unwrap();
        let note = assert_unrecorded(&db, &j, &[&format!("job:scan1d/scan:{}", k + 1)]);
        assert!(note.contains("lies") || note.contains(&format!("0..{n}, not {}", k + 1)), "{note}");
    }
    // The next point's seed under the frame `scan:2`.
    let j = create_optts_job_conn(&db.conn, "OptTS", &input_of(OPTTS_CHILD, &seed(3)), "scan1d", &SourceFrame::Scan { k: 2 }).unwrap();
    assert_unrecorded(&db, &j, &["lies", "job:scan1d/scan:2"]);
    assert_eq!(jobs(&db), before + 3, "D4: every unrecorded child was still created");
}

/// The 2D surface's node refine (§4, F2): `row = nodeRow(i1, i2)` is the 1-based point file and the
/// seed is `read_scan_surface`'s `geometries[row - 1]`; the frame is `{scan, k: row - 1}`. GREEN:
/// Recorded through the fallback (a 2D scan stores no `results.scan`). NEGATIVE CONTROL: the frame
/// `{scan, k: row}` (the 1-based row passed as k) → Unrecorded, the job still created.
#[test]
fn a_2d_node_refine_is_recorded_as_row_minus_one() {
    let db = TestDb::new("l3-scan2d");
    let (dir, synthesized) = surface_2d_job(&db, "surf");
    let surface = crate::results::read_scan_surface(dir.to_str()).unwrap().unwrap();
    assert_eq!(surface.geometries.len(), 100);
    for row in [1usize, 2, 46, 99, 100] {
        let g = &surface.geometries[row - 1];
        let seed = geometry(&g.elements, &g.xyz_angstrom);
        assert_eq!(seed.1, synthesized[row - 1].1, "the panel's reader gives the point file of row {row}");
        let j = create_optts_job_conn(&db.conn, "OptTS", &input_of(OPTTS_CHILD, &seed), "surf", &SourceFrame::Scan { k: row - 1 }).unwrap();
        assert_recorded(&db, &j, &format!("job:surf/scan:{}", row - 1), "surf");

        let off = create_optts_job_conn(&db.conn, "OptTS", &input_of(OPTTS_CHILD, &seed), "surf", &SourceFrame::Scan { k: row }).unwrap();
        let note = assert_unrecorded(&db, &off, &[&format!("job:surf/scan:{row}")]);
        if row < 100 {
            assert!(note.contains("lies"), "{note}");
        } else {
            assert!(note.contains("0..100, not 100"), "{note}");
        }
    }
}

/// A parsed NEB job holding the real converged Menshutkin TS (`_NEB-TS_converged.xyz`) as
/// `neb.ts_geometry`, and the reactant as its final geometry; and the real HCN MEP band.
fn neb_jobs(db: &TestDb) -> Geometry {
    let (neb_input, reactant) = neb_reactant();
    let ts = first_frame(&fixtures().join("neb/input_NEB-TS_converged.xyz"));
    let neb = json!({ "neb": { "iterations": [], "mep": [], "final_barrier_eh": null,
        "ts_geometry": { "elements": ts.0, "xyz_angstrom": ts.1 }, "ts_energy_eh": null } });
    job(db, "neb", "parsed", &neb_input, Some(results(&reactant, neb)));
    reactant
}

/// The NEB band's "Refine TS with OptTS" (§4): `seed = neb.ts_geometry`, read through
/// `read_job_results` (the panel's command), frame `{neb_ts}`. GREEN: Recorded as `job:neb/neb:ts`.
/// NEGATIVE CONTROL: the same seed claimed as the job's final geometry (`{final}`, the reactant here)
/// → Unrecorded.
#[test]
fn the_neb_band_refine_is_recorded_from_the_converged_ts() {
    let db = TestDb::new("l3-nebts");
    neb_jobs(&db);
    let ts = crate::results::read_job_results(&db.conn, "neb").unwrap().unwrap().neb.unwrap().ts_geometry;
    let seed = geometry(&ts.elements, &ts.xyz_angstrom);
    let j = create_optts_job_conn(&db.conn, "OptTS", &input_of(OPTTS_CHILD, &seed), "neb", &SourceFrame::NebTs {}).unwrap();
    assert_recorded(&db, &j, "job:neb/neb:ts", "neb");
    let off = create_optts_job_conn(&db.conn, "OptTS", &input_of(OPTTS_CHILD, &seed), "neb", &SourceFrame::Final {}).unwrap();
    assert_unrecorded(&db, &off, &["lies", "job:neb"]);
}

/// The Connectivity children (§4, F1) — **the chemistry-gate case**. The panel takes `imagIdx =
/// frequencies_cm.findIndex(v < 0)` (asserted here to be `.hess` column 6 of the real saddle, the
/// one imaginary mode), displaces the TS's `final_geometry` at phase ¼ (forward, child 0) and ¾
/// (backward, child 1) so the busiest atom moves δ, and creates them in that order. GREEN: child 0
/// with `{mode, k: imagIdx, delta_ang: +δ}` and child 1 with `−δ` are Recorded, at the default δ = 0.5
/// and at a user δ = 0.35. NEGATIVE CONTROLS, each Unrecorded (the job still created): the signs
/// swapped between the two children; `k = imagIdx + 1`; δ × 1.001.
#[test]
fn the_connectivity_children_are_recorded_with_the_panels_sign_and_order() {
    let db = TestDb::new("l3-mode");
    let (base, f) = saddle_job(&db, "ts", "! r2SCAN-3c OptTS Freq TightSCF\n");
    assert_eq!(f.imaginary_count, 1, "the panel enables Verify only for one imaginary mode");
    let imag_idx = f.frequencies_cm.iter().position(|v| *v < 0.0).expect("an imaginary mode");
    assert_eq!(imag_idx, 6, "findIndex over frequencies_cm is the .hess column (trans/rot zeros included)");
    // The base the panel displaces is the TS job's final geometry, as `read_job_results` gives it.
    let fg = crate::results::read_job_results(&db.conn, "ts").unwrap().unwrap().final_geometry;
    assert_eq!((fg.elements.clone(), fg.xyz_angstrom.clone()), base);

    for delta in [0.5, 0.35] {
        // `buildConnectivityChildren` → `[forwardInput, backwardInput]`; create(input, i).
        let children = [ts_side_frame(&base, &f, imag_idx, delta, 0.25), ts_side_frame(&base, &f, imag_idx, delta, 0.75)];
        let frame = |i: usize| SourceFrame::Mode { k: imag_idx, delta_ang: if i == 0 { delta } else { -delta } };
        for (i, g) in children.iter().enumerate() {
            let j = create_optts_job_conn(&db.conn, "Connectivity", &input_of(OPT_CHILD, g), "ts", &frame(i)).unwrap();
            let sign = if i == 0 { "+" } else { "-" };
            assert_recorded(&db, &j, &format!("job:ts/mode:6:{sign}{delta}"), "ts");
        }
        // The signs swapped between the children.
        for (i, g) in children.iter().enumerate() {
            let j = create_optts_job_conn(&db.conn, "Connectivity", &input_of(OPT_CHILD, g), "ts", &frame(1 - i)).unwrap();
            assert_unrecorded(&db, &j, &["lies", "job:ts/mode:6:"]);
        }
    }
    let fwd = input_of(OPT_CHILD, &ts_side_frame(&base, &f, imag_idx, 0.5, 0.25));
    let j = create_optts_job_conn(&db.conn, "c", &fwd, "ts", &SourceFrame::Mode { k: imag_idx + 1, delta_ang: 0.5 }).unwrap();
    assert_unrecorded(&db, &j, &["lies", "job:ts/mode:7:+0.5"]);
    let j = create_optts_job_conn(&db.conn, "c", &fwd, "ts", &SourceFrame::Mode { k: imag_idx, delta_ang: 0.5 * 1.001 }).unwrap();
    assert_unrecorded(&db, &j, &["lies"]);
    // δ = 0 is no displacement: not recorded, and the create goes on.
    let j = create_optts_job_conn(&db.conn, "c", &fwd, "ts", &SourceFrame::Mode { k: imag_idx, delta_ang: 0.0 }).unwrap();
    assert_unrecorded(&db, &j, &["not finite and non-zero"]);
}

/// The two frames with no v1 caller (§4) each resolve: `{neb_image, k}` (the real HCN MEP band,
/// image 4; control image 5's seed → Unrecorded) and `{final}` (a parsed job's final geometry;
/// control another job's geometry → Unrecorded).
#[test]
fn the_frames_without_a_v1_caller_resolve() {
    let db = TestDb::new("l3-noncaller");
    let band = frames(&fixtures().join("neb_mep/input_MEP_trj.xyz"));
    let hcn = "! XTB NEB\n* xyz 0 1\nC 0 0 0\nN 1.1 0 0\nH -1.0 0 0\n*\n";
    let neb_hcn = json!({ "neb": { "iterations": [], "mep": [], "final_barrier_eh": null,
        "ts_geometry": { "elements": band[0].0, "xyz_angstrom": band[0].1 }, "ts_energy_eh": null } });
    let dir = job(&db, "hcn", "parsed", hcn, Some(results(&band[0], neb_hcn)));
    copy_files(&fixtures().join("neb_mep"), &dir);
    let j = create_optts_job_conn(&db.conn, "img", &input_of(OPTTS_CHILD, &band[4]), "hcn", &SourceFrame::NebImage { k: 4 }).unwrap();
    assert_recorded(&db, &j, "job:hcn/neb:4", "hcn");
    let j = create_optts_job_conn(&db.conn, "img", &input_of(OPTTS_CHILD, &band[5]), "hcn", &SourceFrame::NebImage { k: 4 }).unwrap();
    assert_unrecorded(&db, &j, &["lies", "job:hcn/neb:4"]);

    let reactant = neb_jobs(&db);
    let j = create_optts_job_conn(&db.conn, "fin", &input_of(OPTTS_CHILD, &reactant), "neb", &SourceFrame::Final {}).unwrap();
    assert_recorded(&db, &j, "job:neb", "neb");
    let j = create_optts_job_conn(&db.conn, "fin", &input_of(OPTTS_CHILD, &band[4]), "neb", &SourceFrame::Final {}).unwrap();
    assert_unrecorded(&db, &j, &["job:neb"]);
}

/// D4 at the command: a source that does not resolve (a draft, a failed job) or an input with no
/// readable block is Unrecorded with its reason and the child is created; the referential check is
/// unchanged (a missing source job is `NotFound`, nothing created).
#[test]
fn a_source_that_does_not_resolve_never_refuses_the_create() {
    let db = TestDb::new("l3-d4");
    let dir = scan_1d_job(&db, "scan1d");
    let seed = first_frame(&dir.join("input.003.xyz"));
    db.conn.execute("UPDATE jobs SET status = 'failed' WHERE id = 'scan1d'", []).unwrap();
    let j = create_optts_job_conn(&db.conn, "x", &input_of(OPTTS_CHILD, &seed), "scan1d", &SourceFrame::Scan { k: 2 }).unwrap();
    assert_unrecorded(&db, &j, &["source job `scan1d` did not end in success (`failed`)"]);
    db.conn.execute("UPDATE jobs SET status = 'parsed' WHERE id = 'scan1d'", []).unwrap();
    let j = create_optts_job_conn(&db.conn, "x", &format!("{OPTTS_CHILD}* xyzfile 0 1 seed.xyz\n"), "scan1d", &SourceFrame::Scan { k: 2 }).unwrap();
    assert_unrecorded(&db, &j, &["no readable `* xyz` block"]);
    let before = jobs(&db);
    let r = create_optts_job_conn(&db.conn, "x", &input_of(OPTTS_CHILD, &seed), "gone", &SourceFrame::Scan { k: 2 });
    assert!(matches!(r, Err(AppError::NotFound(_))), "{r:?}");
    assert_eq!(jobs(&db), before);
}

/// The JSON the panels send (`sourceFrame`), read by serde: `kind` in snake_case, the fields `k` and
/// `delta_ang` as written. A camelCase `deltaAng`, an unknown kind, an extra field or a negative `k`
/// are refused at the boundary — never silently another frame. NEGATIVE CONTROL (`ctl:frame_unit`):
/// make `Final` a unit variant again → `{"kind":"final","k":3}` reads as `Final` → red.
#[test]
fn the_source_frame_reads_the_shapes_the_panels_send() {
    let read = |s: &str| serde_json::from_str::<SourceFrame>(s);
    assert_eq!(read(r#"{"kind":"scan","k":3}"#).unwrap(), SourceFrame::Scan { k: 3 });
    assert_eq!(read(r#"{"kind":"neb_ts"}"#).unwrap(), SourceFrame::NebTs {});
    assert_eq!(read(r#"{"kind":"neb_image","k":2}"#).unwrap(), SourceFrame::NebImage { k: 2 });
    assert_eq!(read(r#"{"kind":"final"}"#).unwrap(), SourceFrame::Final {});
    assert_eq!(read(r#"{"kind":"mode","k":6,"delta_ang":-0.5}"#).unwrap(), SourceFrame::Mode { k: 6, delta_ang: -0.5 });
    for bad in [
        r#"{"kind":"mode","k":6,"deltaAng":0.5}"#,
        r#"{"kind":"nebTs"}"#,
        r#"{"kind":"goat","k":1}"#,
        r#"{"kind":"final","k":3}"#,
        r#"{"kind":"scan","k":-1}"#,
        r#"{"kind":"scan"}"#,
        r#""job:a/scan:1""#,
    ] {
        assert!(read(bad).is_err(), "{bad} must be refused");
    }
    // The field-less frames write back as the panels send them (no `{}` leaks into the JSON).
    assert_eq!(serde_json::to_string(&SourceFrame::Final {}).unwrap(), r#"{"kind":"final"}"#);
    assert_eq!(serde_json::to_string(&SourceFrame::NebTs {}).unwrap(), r#"{"kind":"neb_ts"}"#);
    // The claim each frame makes is the canonical ref of the same kind and index.
    assert_eq!(SourceFrame::Scan { k: 7 }.claim("j").to_string(), "job:j/scan:7");
    assert_eq!(SourceFrame::NebTs {}.claim("j").to_string(), "job:j/neb:ts");
    assert_eq!(SourceFrame::NebImage { k: 0 }.claim("j").to_string(), "job:j/neb:0");
    assert_eq!(SourceFrame::Final {}.claim("j").to_string(), "job:j");
    assert_eq!(SourceFrame::Mode { k: 6, delta_ang: -0.35 }.claim("j").to_string(), "job:j/mode:6:-0.35");
}

/// The shapes both suites hold to (`tests/fixtures/lineage/source_frames.json`; the TypeScript half is
/// `src/jobs/lineage.test.ts`): every `accepted` shape reads and writes back as the same JSON, every
/// `refused` one is refused, and `accepted` covers every kind. NEGATIVE CONTROL
/// (`ctl:shared_frame_shape`): rename `delta_ang` to `deltaAng` in the fixture's `mode` shape → red here
/// (and in the TypeScript test, which builds `delta_ang`).
#[test]
fn the_shared_source_frame_shapes_read_and_write_back() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/lineage/source_frames.json"
    )))
    .unwrap();
    let mut kinds = std::collections::BTreeSet::new();
    for shape in fixture["accepted"].as_array().unwrap() {
        let frame: SourceFrame = serde_json::from_value(shape.clone())
            .unwrap_or_else(|e| panic!("[ctl:shared_frame_shape] {shape} must read: {e}"));
        assert_eq!(&serde_json::to_value(frame).unwrap(), shape, "[ctl:shared_frame_shape] {shape} writes back as sent");
        kinds.insert(shape["kind"].as_str().unwrap().to_string());
    }
    assert_eq!(kinds.into_iter().collect::<Vec<_>>(), ["final", "mode", "neb_image", "neb_ts", "scan"], "every kind");
    for shape in fixture["refused"].as_array().unwrap() {
        assert!(serde_json::from_value::<SourceFrame>(shape.clone()).is_err(), "{shape} must be refused");
    }
}

/// The saddle TS the Connectivity fixture starts from: its input (the header below, then the scene
/// emitter's block), its `final_geometry`, and the frequency fields the panel reads — written from
/// the verified `.hess` reader (`saddle_frequencies`), so the TypeScript side displaces exactly what
/// Rust stores.
const SADDLE_TS_HEADER: &str = "! r2SCAN-3c OptTS Freq TightSCF\n";
const SADDLE_TS_FIXTURE: &str = "lineage/saddle_ts.json";
const CONNECTIVITY_FIXTURE: &str = "lineage/connectivity_children.json";
/// Set to `1` to rewrite the Rust-written fixture (`saddle_ts.json`) instead of checking it; the
/// TypeScript test takes the same variable for `connectivity_children.json`. With it set, the
/// rewritten side's byte-compare is green by construction (it checks nothing); the other side's check
/// still runs. Set it for one command only — never exported in a shell or CI.
const FIXTURES_WRITE: &str = "LINEAGE_FIXTURES_WRITE";

/// `saddle_ts.json` as Rust reads the saddle now: one key per line, each value compact.
fn saddle_ts_fixture() -> String {
    use crate::mcp::tools::mode_tests::{saddle_frequencies, saddle_geometry};
    let g = saddle_geometry();
    let f = saddle_frequencies();
    let input = input_of(SADDLE_TS_HEADER, &(g.elements.clone(), g.xyz_angstrom.clone()));
    let c = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
    format!(
        "{{\n  \"_comment\": {},\n  \"ts_input\": {},\n  \"final_geometry\": {},\n  \"frequencies\": {}\n}}\n",
        c(json!("ADR-031 L3: the saddle TS (hess_saddle.*) as Rust stores it — the TS job's input, final_geometry, and the frequency fields the Connectivity panel reads. Written by lineage/writer_tests.rs (the_saddle_fixture_is_the_saddle_rust_reads, LINEAGE_FIXTURES_WRITE=1); read by src/scene/connectivity.fixture.test.ts, which builds connectivity_children.json from it.")),
        c(json!(input)),
        c(json!({ "elements": g.elements, "xyz_angstrom": g.xyz_angstrom })),
        c(json!({
            "frequencies_cm": f.frequencies_cm,
            "imaginary_count": f.imaginary_count,
            "n_modes": f.n_modes,
            "normal_modes": f.normal_modes,
        })),
    )
}

/// `saddle_ts.json` is the saddle Rust reads, byte for byte (rewritten under `LINEAGE_FIXTURES_WRITE=1`).
/// NEGATIVE CONTROL (`ctl:saddle_fixture`): change one digit of `ts_input` in the file → red.
#[test]
fn the_saddle_fixture_is_the_saddle_rust_reads() {
    let path = super::tests::fixtures().join(SADDLE_TS_FIXTURE);
    let want = saddle_ts_fixture();
    if std::env::var(FIXTURES_WRITE).as_deref() == Ok("1") {
        std::fs::write(&path, &want).unwrap();
    }
    let got = std::fs::read_to_string(&path).unwrap();
    assert!(got == want, "[ctl:saddle_fixture] {} is not the saddle Rust reads; rewrite it with {FIXTURES_WRITE}=1", path.display());
}

/// The L1 carry (LOW-4): the Connectivity children **as the TypeScript builds them** — the real
/// `buildConnectivityChildren` and `connectivityFrames` on the saddle (`connectivity_children.json`,
/// written and checked by `src/scene/connectivity.fixture.test.ts`) — go through the real
/// `create_optts_job_conn` with the frame the panel sends, read by serde from the JSON the panel
/// sends. GREEN: child 0 Recorded `job:ts/mode:6:+δ`, child 1 `-δ`, for each δ. CONTROL (each child
/// still created): a child under its sibling's frame → Unrecorded.
///
/// A drift between the two sides goes red on one of them: the TypeScript test fails when its build
/// no longer gives the committed file; this test fails when Rust no longer records what the file
/// holds. NEGATIVE CONTROL (`ctl:ts_mode_fixture`): swap the signs in `connectivityFrames` → the
/// TypeScript test is red; rewrite the file under that swap (`LINEAGE_FIXTURES_WRITE=1`) → this test
/// is red ("lies … from `job:ts/mode:6:-0.5`").
#[test]
fn the_typescript_connectivity_children_are_recorded() {
    let db = TestDb::new("l3-ts-mode");
    saddle_job(&db, "ts", SADDLE_TS_HEADER);
    let saddle: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(super::tests::fixtures().join(SADDLE_TS_FIXTURE)).unwrap()).unwrap();
    assert_eq!(
        get_job_conn(&db.conn, "ts").unwrap().input_content,
        saddle["ts_input"].as_str().unwrap(),
        "the TS job is the one the TypeScript built from"
    );
    let fixture: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(super::tests::fixtures().join(CONNECTIVITY_FIXTURE)).unwrap()).unwrap();
    let children = fixture["children"].as_array().unwrap();
    assert_eq!(children.len(), 4, "two δ, two children each");
    let frame_of = |c: &serde_json::Value| -> SourceFrame { serde_json::from_value(c["source_frame"].clone()).unwrap() };
    for c in children {
        let (index, delta) = (c["index"].as_u64().unwrap(), c["delta_ang"].as_f64().unwrap());
        let input = c["input_content"].as_str().unwrap();
        let j = create_optts_job_conn(&db.conn, "Connectivity", input, "ts", &frame_of(c)).unwrap();
        let sign = if index == 0 { "+" } else { "-" };
        assert_recorded(&db, &j, &format!("job:ts/mode:6:{sign}{delta}"), "ts");
        // The sibling's frame (same δ, the other index).
        let sibling = children
            .iter()
            .find(|o| o["delta_ang"].as_f64() == Some(delta) && o["index"].as_u64() == Some(1 - index))
            .unwrap();
        let j = create_optts_job_conn(&db.conn, "Connectivity", input, "ts", &frame_of(sibling)).unwrap();
        assert_unrecorded(&db, &j, &["lies", "job:ts/mode:6:"]);
    }
}

// ─────────────────────────── create_reopt_job ───────────────────────────

/// The DFT re-opt fan-out (§4): `conf.index` is the member's position in `read_job_ensemble`'s text,
/// and the child claims `job:<goat>/goat:<index>`. GREEN: each member Recorded, the v15 pair written.
/// NEGATIVE CONTROLS (each child still created, its v15 pair still written): member 1's geometry
/// under index 0; an index past the ensemble; a negative index.
#[test]
fn a_reopt_child_is_recorded_as_its_ensemble_member() {
    let db = TestDb::new("l3-reopt");
    let src = fixtures().join("goat/c6a2c1b4");
    let dir = job(&db, "goat", "completed", &std::fs::read_to_string(src.join("input.inp")).unwrap(), None);
    copy_files(&src, &dir);
    let text = crate::commands::jobs::read_ensemble_text("goat", dir.to_str()).unwrap();
    let members: Vec<Geometry> =
        crate::parse::xyz::XyzFile::parse(&text).unwrap().frames_witness().into_iter().map(|(e, x, _)| (e, x)).collect();
    assert_eq!(members.len(), 2);
    let v15 = |id: &str| -> (Option<String>, Option<i64>) {
        db.conn
            .query_row("SELECT source_ensemble_job_id, source_conformer_index FROM jobs WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
    };
    for (index, m) in members.iter().enumerate() {
        let j = create_reopt_job_conn(&db.conn, &format!("re-opt #{}", index + 1), &input_of(OPT_CHILD, m), "goat", index as i64).unwrap();
        assert_recorded(&db, &j, &format!("job:goat/goat:{index}"), "goat");
        assert_eq!(v15(&j.id), (Some("goat".into()), Some(index as i64)));
    }
    let j = create_reopt_job_conn(&db.conn, "off", &input_of(OPT_CHILD, &members[1]), "goat", 0).unwrap();
    assert_unrecorded(&db, &j, &["lies", "job:goat/goat:0"]);
    let j = create_reopt_job_conn(&db.conn, "past", &input_of(OPT_CHILD, &members[1]), "goat", 2).unwrap();
    assert_unrecorded(&db, &j, &["does not resolve", "0..2, not 2"]);
    let j = create_reopt_job_conn(&db.conn, "neg", &input_of(OPT_CHILD, &members[0]), "goat", -1).unwrap();
    assert_unrecorded(&db, &j, &["conformer index `-1` is not a 0-based index"]);
    assert_eq!(v15(&j.id), (Some("goat".into()), Some(-1)), "the v15 pair is written as before");
}

// ─────────────────────────── create_neb_job (D3) ───────────────────────────

/// `create_neb_job` from New Job (§4, D3). The real Menshutkin NEB-TS input is `buildNebInput`'s
/// shape: `%neb` (`NEB_End_XYZFile "product.xyz"`) before the **one** inline `* xyz` block, the
/// reactant. GREEN: Recorded as `job:<reactant>`, never the product. NEGATIVE CONTROLS (the NEB job
/// still created, its aux file, pathway and group written as before): the buffer with one atom moved
/// by 1e-3 Å (an edited buffer); the product's geometry in the buffer; an `* xyzfile` buffer.
#[test]
fn the_neb_job_records_its_reactant_and_an_edited_buffer_is_unrecorded() {
    let db = TestDb::new("l3-neb");
    let (inp, reactant) = neb_reactant();
    let opener = inp.lines().filter(|l| l.trim_start().starts_with('*') && l.trim() != "*").count();
    assert_eq!(opener, 1, "one inline block: the first-block comparison judges the whole claim");
    job(&db, "react", "parsed", &input_of("! r2SCAN-3c Opt\n", &reactant), Some(results(&reactant, json!({}))));
    let mut product = reactant.clone();
    product.1[9][2] += 1.5; // the iodide leaves
    job(&db, "prod", "parsed", &input_of("! r2SCAN-3c Opt\n", &product), Some(results(&product, json!({}))));
    db.conn.execute_batch(
        "INSERT INTO reactions (id, name, description) VALUES ('rx', 'Menshutkin', NULL);
         INSERT INTO pathways (id, reaction_id, label) VALUES ('pw', 'rx', 'sn2');
         INSERT INTO groups (id, name, parent_id) VALUES ('g', 'study', NULL);
         UPDATE jobs SET pathway_id = 'pw', group_id = 'g' WHERE id = 'react';",
    )
    .unwrap();
    let product_xyz = "19\nproduct\n...\n";
    let check_others = |j: &Job| {
        let aux: String = db.conn.query_row("SELECT aux_files_json FROM jobs WHERE id = ?1", [&j.id], |r| r.get(0)).unwrap();
        assert!(aux.contains("product.xyz"), "{aux}");
        assert_eq!((j.pathway_id.as_deref(), j.group_id.as_deref()), (Some("pw"), Some("g")));
    };

    let j = create_neb_job_conn(&db.conn, "NEB", &inp, product_xyz, "react", "prod").unwrap();
    assert_recorded(&db, &j, "job:react", "react");
    check_others(&j);

    let mut moved = reactant.clone();
    moved.1[9][2] += 1e-3;
    let j = create_neb_job_conn(&db.conn, "NEB edited", &with_block(&inp, &moved), product_xyz, "react", "prod").unwrap();
    assert_unrecorded(&db, &j, &["atom 9 (I) lies 1.0e-3 Å from `job:react`"]);
    check_others(&j);

    let j = create_neb_job_conn(&db.conn, "NEB swapped", &with_block(&inp, &product), product_xyz, "react", "prod").unwrap();
    assert_unrecorded(&db, &j, &["atom 9 (I) lies", "`job:react`"]);
    let xyzfile = inp.lines().take_while(|l| !l.starts_with("* xyz")).collect::<Vec<_>>().join("\n") + "\n* xyzfile 0 1 r.xyz\n";
    let j = create_neb_job_conn(&db.conn, "NEB xyzfile", &xyzfile, product_xyz, "react", "prod").unwrap();
    assert_unrecorded(&db, &j, &["no readable `* xyz` block"]);
}

// ─────────────────────────── MCP step A's stamp ───────────────────────────

/// `mcp_source_stamp` (§9) is Recorded with the canonical form of every source MCP's parser takes —
/// the shared fixture's MCP texts and their non-canonical spellings (`scan:007` → `scan:7`) — with
/// `source_job_id = f(ref)` (NULL for a molecule or a SMILES). It never fails: a text MCP's parser
/// refuses (unreachable after `resolve_source`, which parsed it) is Unrecorded with the reason.
#[test]
fn the_mcp_stamp_is_the_canonical_form_of_the_parsed_source() {
    let cases = [
        ("job:6ab7", "job:6ab7", Some("6ab7")),
        ("job:6ab7/scan:007", "job:6ab7/scan:7", Some("6ab7")),
        ("job:6ab7/neb:ts", "job:6ab7/neb:ts", Some("6ab7")),
        ("job:6ab7/neb:03", "job:6ab7/neb:3", Some("6ab7")),
        ("job:6ab7/goat:0", "job:6ab7/goat:0", Some("6ab7")),
        ("molecule:m1", "molecule:m1", None),
        ("smiles:F/C=C/F", "smiles:F/C=C/F", None),
        ("smiles:c1ccccc1/mode:1:+1", "smiles:c1ccccc1/mode:1:+1", None),
        ("job:a:b", "job:a:b", Some("a:b")),
    ];
    for (text, canonical, id) in cases {
        assert_eq!(
            mcp_source_stamp(text),
            SourceStamp::Recorded { source_ref: canonical.into(), source_job_id: id.map(str::to_string) },
            "{text}"
        );
    }
    let v: serde_json::Value =
        serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/lineage/lineage_refs.json"))).unwrap();
    let mut mcp_texts = 0;
    for case in v["canonical"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        if crate::mcp::resolve::SourceRef::parse(text).is_ok() {
            mcp_texts += 1;
            assert!(matches!(mcp_source_stamp(text), SourceStamp::Recorded { source_ref, .. } if source_ref == text), "{text}");
        }
    }
    assert!(mcp_texts >= 10, "{mcp_texts}");
    let SourceStamp::Unrecorded { note } = mcp_source_stamp("job:x/mode:6:+0.3") else { panic!("mode: is not MCP's") };
    assert!(note.contains("does not parse"), "{note}");
}

// ─────────────────────────── L2's carried pins ───────────────────────────

/// L2 LOW-1: the write boundary refuses an Unrecorded stamp with an **empty** note (the reason is
/// never blank) — `columns()` and the insert through it, which leaves no job. The DB CHECK admits an
/// empty note, so only `columns()` holds this. NEGATIVE CONTROL (`ctl:empty_note`): drop
/// `note.is_empty() ||` from `SourceStamp::columns` → both refusals are gone → red.
#[test]
fn an_empty_unrecorded_note_is_refused_at_the_write_boundary() {
    let empty = SourceStamp::Unrecorded { note: String::new() };
    assert!(matches!(empty.columns(), Err(AppError::Internal(_))), "[ctl:empty_note] columns()");
    let db = TestDb::new("l3-empty-note");
    let before = jobs(&db);
    let r = create_job_with_source_conn(&db.conn, "t", "! SP", None, None, &empty);
    assert!(matches!(r, Err(AppError::Internal(_))), "[ctl:empty_note] the insert: {r:?}");
    assert_eq!(jobs(&db), before, "a refused stamp leaves no job");
    // The DB itself would take it: the guard is ours.
    db.conn.execute("INSERT INTO jobs (id, title, input_content, source_note) VALUES ('raw', 't', '! SP', '')", []).unwrap();
    assert_eq!(get_job_conn(&db.conn, "raw").unwrap().source_note.as_deref(), Some(""));
}

/// An SQL string literal that **writes** one of the three stamp columns: it names a column (as a
/// word) and is an INSERT, an UPDATE or a REPLACE (`REPLACE INTO jobs …`, SQLite's alias of `INSERT
/// OR REPLACE`).
fn writes_a_stamp_column(literal: &str) -> bool {
    let lower = literal.to_ascii_lowercase();
    let word = |w: &str| {
        lower.match_indices(w).any(|(at, _)| {
            let before = lower[..at].chars().next_back();
            let after = lower[at + w.len()..].chars().next();
            let edge = |c: Option<char>| !c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            edge(before) && edge(after)
        })
    };
    ["source_ref", "source_job_id", "source_note"].iter().any(|c| word(c)) && (word("insert") || word("update") || word("replace"))
}

/// The body of `fn <signature>` in `src`, up to its closing brace at column 0.
fn fn_body<'a>(src: &'a str, signature: &str) -> &'a str {
    let start = src.find(signature).unwrap_or_else(|| panic!("{signature} exists"));
    &src[start..start + src[start..].find("\n}\n").expect("the fn ends")]
}

/// L2 LOW-2 / ADR §1 ("a test pins that every insert path goes through it"): in the production
/// sources, the only SQL that writes `source_ref` / `source_job_id` / `source_note` is
/// - the job insert, `create_job_with_source_conn`'s INSERT, whose columns come from `stamp.columns()`;
/// - the backfill writer, `write_backfilled_stamp_conn`'s UPDATE, the same;
/// - the delete's nulling (§6), `UPDATE jobs SET source_job_id = NULL WHERE source_job_id = ?1`.
///
/// So no stamp is written by a later UPDATE (§5), and every stamp written passes `columns()`. Every
/// writer above (the three derived commands, MCP step A) reaches the columns only through the first.
///
/// **What the scan does not see** (L3 verifier LOW): it reads whole string literals of production
/// code, one at a time. SQL assembled at run time — `format!`, `concat!`, a `const` pieced together,
/// or the verb in one literal and the column in another — is invisible to it, and so is a write
/// through a view or a trigger defined elsewhere. Such a write would go around `columns()` unseen;
/// there the review is the guard. NEGATIVE CONTROL (`ctl:stray_write`): add `conn.execute("UPDATE jobs SET source_ref = ?1 WHERE id
/// = ?2", …)` to any production file → a fourth hit → red.
#[test]
fn every_write_of_the_stamp_columns_is_one_of_the_known_writers() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    crate::text_guard_tests::rust_sources(&root, &mut files);
    assert!(files.len() > 50, "the scan found the sources: {}", files.len());
    let mut hits: Vec<(String, String)> = Vec::new();
    for file in &files {
        let src = std::fs::read_to_string(file).unwrap();
        let rel = file.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        for literal in crate::text_guard_tests::string_literals(crate::text_guard_tests::production(&src)) {
            if writes_a_stamp_column(&literal) {
                hits.push((rel.clone(), literal));
            }
        }
    }
    hits.sort();
    let summary: Vec<String> = hits.iter().map(|(f, l)| format!("{f}: {}", l.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
    assert_eq!(hits.len(), 3, "[ctl:stray_write] the writes of the stamp columns:\n{}", summary.join("\n"));
    let at = |file: &str, prefix: &str| {
        hits.iter().any(|(f, l)| f == file && l.trim_start().starts_with(prefix))
    };
    assert!(at("commands/jobs.rs", "INSERT INTO jobs (id, title, input_content, status, scene_json"), "{summary:?}");
    assert!(at("commands/jobs.rs", "UPDATE jobs SET source_job_id = NULL WHERE source_job_id = ?1"), "{summary:?}");
    assert!(at("lineage/backfill.rs", "UPDATE jobs SET source_ref = ?2"), "{summary:?}");

    // Each stamp writer takes its columns from `columns()`, and the nulling lives in the delete.
    let jobs_rs = std::fs::read_to_string(root.join("commands/jobs.rs")).unwrap();
    let insert = fn_body(&jobs_rs, "pub(crate) fn create_job_with_source_conn(");
    assert!(insert.contains("let source = stamp.columns()?;") && insert.contains("INSERT INTO jobs"), "{insert}");
    let delete = fn_body(&jobs_rs, "pub(crate) fn delete_job_conn(");
    assert!(delete.contains("UPDATE jobs SET source_job_id = NULL WHERE source_job_id = ?1"));
    let backfill = std::fs::read_to_string(root.join("lineage/backfill.rs")).unwrap();
    let writer = fn_body(&backfill, "pub(crate) fn write_backfilled_stamp_conn(");
    assert!(writer.contains("let columns = stamp.columns()?;") && writer.contains("UPDATE jobs SET source_ref"), "{writer}");
}

/// The scan's own matcher: it finds a write of each column, and passes a read and the DDL.
#[test]
fn the_stamp_write_matcher_tells_writes_from_reads() {
    assert!(writes_a_stamp_column("UPDATE jobs SET source_ref = ?1 WHERE id = ?2"));
    assert!(writes_a_stamp_column("update jobs set source_note = ?1"));
    assert!(writes_a_stamp_column("INSERT INTO jobs (id, source_job_id) VALUES (?1, ?2)"));
    assert!(writes_a_stamp_column("REPLACE INTO jobs (id, source_ref) VALUES (?1, ?2)"));
    assert!(!writes_a_stamp_column("SELECT source_ref, source_job_id, source_note FROM jobs"));
    assert!(!writes_a_stamp_column("TEXT CHECK (source_note IS NULL OR (source_ref IS NULL))"));
    assert!(!writes_a_stamp_column("UPDATE jobs SET source_ensemble_job_id = NULL WHERE source_ensemble_job_id = ?1"));
    assert!(!writes_a_stamp_column("UPDATE jobs SET my_source_ref_x = 1"));
}
