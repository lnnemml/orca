//! Tests for the SI export's wiring (`commands::si_export_run`) on real migrated databases and real
//! job directories in a scratch folder: the bundle-shaped fixture (codes, job ids, the xyz list), the
//! refusals (both path guards, stale results), the post-conditions (every written file read back;
//! the database re-read, N-MED-3) and the plan. Each invariant's named assertion goes red under the
//! control listed on its test. Nothing here touches the real data directory: the guards get scratch
//! roots.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, Connection};

use super::*;
use crate::commands::si_codes_store::seed_conn;
use crate::db::init_db;
use crate::results::PARSER_VERSION;

/// A canonical lower-case UUID per number, distinct in its first 8 characters.
fn id(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-{n:012x}")
}

/// A migrated database, a jobs root, a destination and a scratch "app data" root.
struct Lab {
    db: DbState,
    dir: PathBuf,
    jobs_root: PathBuf,
    dest: PathBuf,
    guards: ExportGuards,
}

impl Lab {
    fn new(tag: &str) -> Lab {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("orcastudio-si-export-{tag}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir.join("db")).unwrap();
        let (jobs_root, dest, app) = (dir.join("jobs"), dir.join("dest"), dir.join("appdata"));
        for d in [&jobs_root, &dest, &app] {
            std::fs::create_dir_all(d).unwrap();
        }
        let guards = ExportGuards { jobs_root: jobs_root.clone(), app_data_root: Some(app) };
        Lab { db: DbState(Mutex::new(conn)), dir, jobs_root, dest, guards }
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap()
    }

    fn group(&self, gid: &str, name: &str, parent: Option<&str>, created_at: &str) {
        self.conn().execute("INSERT INTO groups (id, name, parent_id, created_at) VALUES (?1, ?2, ?3, ?4)", params![gid, name, parent, created_at]).unwrap();
    }

    /// A job; with `dir`, a canonical directory holding curated files, a `.gbw` and a `scratch/`
    /// subdirectory.
    #[allow(clippy::too_many_arguments)]
    fn job(&self, n: u32, title: &str, status: &str, group: &str, created_at: &str, input: &str, dir: bool) -> String {
        let job_id = id(n);
        let job_dir = dir.then(|| {
            let d = self.jobs_root.join(&job_id);
            std::fs::create_dir_all(d.join("scratch")).unwrap();
            std::fs::write(d.join("input.inp"), input).unwrap();
            std::fs::write(d.join("output.out"), format!("ORCA output of {title}\n")).unwrap();
            std::fs::write(d.join("input.property.txt"), "$Geometry\n").unwrap();
            std::fs::write(d.join("input.gbw"), [0u8; 64]).unwrap();
            d.to_string_lossy().into_owned()
        });
        let completed = (!matches!(status, "draft" | "queued" | "running" | "cancelling")).then_some("2026-12-02 09:00:00");
        self.conn()
            .execute(
                "INSERT INTO jobs (id, title, input_content, status, job_dir, group_id, created_at, completed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![job_id, title, input, status, job_dir, group, created_at, completed],
            )
            .unwrap();
        job_id
    }

    /// A results row: energies around `e`, the verdict, a geometry, and the parser version.
    fn results(&self, job_id: &str, e: f64, n_imag: Option<i64>, converged: Option<bool>, geometry: &[(&str, [f64; 3])], parser_version: u32) {
        let data = serde_json::json!({
            "converged": converged,
            "final_geometry": {
                "elements": geometry.iter().map(|(el, _)| *el).collect::<Vec<_>>(),
                "xyz_angstrom": geometry.iter().map(|(_, xyz)| *xyz).collect::<Vec<_>>(),
            },
            "thermochemistry": { "temperature_k": 298.15 },
        });
        self.conn()
            .execute(
                "INSERT INTO results (job_id, final_energy_eh, free_energy_g_eh, enthalpy_h_eh, zpe_eh, imaginary_count, data_json, parser_version) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![job_id, e, e + 0.012_345_678_9, e + 0.03, 0.05, n_imag, data.to_string(), parser_version],
            )
            .unwrap();
    }

    fn export(&self, request: &SiRequest) -> Result<ExportReport, AppError> {
        export_group_si_with(&self.db, request, &self.dest, &self.guards, &|_| {})
    }

    fn code_rows(&self) -> i64 {
        self.conn().query_row("SELECT COUNT(*) FROM si_codes", [], |r| r.get(0)).unwrap()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

const WATER: [(&str, [f64; 3]); 3] = [("O", [0.0, 0.0, 0.117_300_123_456]), ("H", [0.0, 0.757_160_987_654_321, -0.469_200_5]), ("H", [0.0, -0.757_160_987_654_321, -0.469_200_5])];

fn request(group_id: &str, prefixes: &[(&str, &str)], new_prefixes: &[&str], allow_stale: bool) -> SiRequest {
    SiRequest {
        group_id: group_id.into(),
        prefixes: prefixes.iter().map(|(u, p)| (u.to_string(), p.to_string())).collect(),
        new_prefixes: new_prefixes.iter().map(|p| p.to_string()).collect(),
        allow_stale,
    }
}

/// The bundle-shaped tree (ADR-021 B12 amendment, live-gate shape): a root with three stage groups,
/// nested and colliding Ukrainian sub-groups, opt / OptTS / constrained / COpt / scan / NEB / SP /
/// IRC / MD jobs, one live, one dirless, one draft, two stale (one qualifying), and a prior numbering
/// seeded through A1's `seed_conn` (with a reserved row of a deleted job).
fn sultones(lab: &Lab) {
    lab.group("g0", "Sultones", None, "2026-11-01 00:00:00");
    lab.group("g1", "E1 мінімуми Дікмана", Some("g0"), "2026-11-01 00:00:01");
    lab.group("g1a", "кінці", Some("g1"), "2026-11-01 00:00:02");
    lab.group("g2", "E2 TS", Some("g0"), "2026-11-01 00:00:03");
    lab.group("g4", "E4 переранжування", Some("g0"), "2026-11-01 00:00:04");
    lab.group("g4a", "переранжування", Some("g4"), "2026-11-01 00:00:05");
    lab.group("g4b", "переранжування", Some("g4"), "2026-11-01 00:00:06");

    let t = |m: u32| format!("2026-12-01 10:{m:02}:00");
    let j1 = lab.job(1, "Огляд SP", "parsed", "g0", &t(1), "! r2SCAN-3c\n", true);
    lab.results(&j1, -76.1, None, None, &WATER, PARSER_VERSION);
    let j2 = lab.job(2, "Естер opt", "parsed", "g1", &t(2), "! r2SCAN-3c Opt Freq\n", true);
    lab.results(&j2, -76.123_456_789_012_34, Some(0), Some(true), &WATER, PARSER_VERSION);
    let j3 = lab.job(3, "TS1 OptTS", "parsed", "g1", &t(3), "! r2SCAN-3c OptTS Freq\n", true);
    lab.results(&j3, -76.2, Some(1), Some(true), &WATER, PARSER_VERSION);
    let j4 = lab.job(4, "Естер constrained", "parsed", "g1", &t(4), "! r2SCAN-3c Opt\n%geom Constraints {B 0 1 C} end end\n", true);
    lab.results(&j4, -76.3, None, Some(true), &WATER, PARSER_VERSION);
    let j5 = lab.job(5, "скан C–O", "parsed", "g1a", &t(5), "! XTB Opt\n%geom Scan\n B 0 1 = 1.4, 2.4, 6\nend\nend\n", true);
    lab.results(&j5, -5.1, None, None, &WATER, PARSER_VERSION);
    let j6 = lab.job(6, "COpt естер", "parsed", "g1a", &t(6), "! XTB COpt\n", true);
    lab.results(&j6, -5.2, None, Some(true), &WATER, PARSER_VERSION);
    let j7 = lab.job(7, "NEB-TS", "parsed", "g2", &t(7), "! XTB NEB-TS\n", true);
    lab.results(&j7, -5.3, None, None, &WATER, PARSER_VERSION);
    lab.job(8, "живий", "running", "g2", &t(8), "! r2SCAN-3c Opt\n", true);
    lab.job(9, "без теки", "failed", "g2", &t(9), "! r2SCAN-3c Opt\n", false);
    lab.job(10, "чернетка", "draft", "g2", &t(10), "! r2SCAN-3c Opt\n", false);
    let j11 = lab.job(11, "старий opt", "parsed", "g4", &t(11), "! r2SCAN-3c Opt\n", true);
    lab.results(&j11, -76.4, Some(0), Some(true), &WATER, 6);
    let j12 = lab.job(12, "старий SP", "parsed", "g4", &t(12), "! r2SCAN-3c\n", true);
    lab.results(&j12, -76.5, None, None, &WATER, 6);
    let j13 = lab.job(13, "IRC", "parsed", "g4a", &t(13), "! XTB IRC\n", true);
    lab.results(&j13, -5.4, None, Some(true), &WATER, PARSER_VERSION);
    let j14 = lab.job(14, "MD", "parsed", "g4b", &t(14), "! XTB MD\n", true);
    lab.results(&j14, -5.5, None, Some(true), &WATER, PARSER_VERSION);

    let seed = format!("\u{feff}code,job_id,title\r\nE1-001,{},Естер\r\nE1-002,{},TS1\r\nE4-261,{},old\r\nE2-037,{},deleted\r\n", id(2), id(3), id(11), id(99));
    let report = seed_conn(&lab.conn(), &seed, false).unwrap();
    assert_eq!((report.inserted, report.reserved_missing_jobs.len()), (4, 1));
}

fn sultones_request(allow_stale: bool) -> SiRequest {
    request("g0", &[("g0", "S"), ("g1", "E1"), ("g2", "E2"), ("g4", "E4")], &["S"], allow_stale)
}

/// The written `INDEX.csv` as rows of fields (header first).
fn index_rows(root: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(root.join("INDEX.csv")).unwrap();
    crate::csv::parse_records(crate::csv::strip_bom(&text)).unwrap().into_iter().map(|r| r.fields).collect()
}

/// The bundle-shaped export: the codes per job id (seeded codes kept, new ones after each prefix's
/// maximum over every row in folder order, the reserved E2-037 never reissued, the draft uncoded),
/// the exact `SI_geometries/` list, `kind` / `constrained`, no directory for the live, dirless and
/// draft jobs, the colliding Ukrainian sub-groups, and the README's stale list (the stale job that
/// qualified is not on it). NEGATIVE CONTROLS: give a live job a directory → red at
/// `[ctl:live_no_dir]`; list every stale job in the README → red at `[ctl:readme_stale]`.
#[test]
fn the_bundle_shaped_tree_exports_its_codes_and_geometries() {
    let lab = Lab::new("bundle");
    sultones(&lab);
    let report = lab.export(&sultones_request(true)).unwrap_or_else(|e| panic!("[ctl:si_writer] the export failed: {e:?}"));
    let root = PathBuf::from(&report.export_dir);
    assert_eq!(root.file_name().unwrap(), "sultones-si-export");

    let rows = index_rows(&root);
    let codes: Vec<(String, String)> = rows[1..].iter().map(|r| (r[1].clone(), r[0].clone())).collect();
    let want: Vec<(String, String)> = [
        (1, "S-001"),
        (2, "E1-001"),
        (3, "E1-002"),
        (4, "E1-003"),
        (5, "E1-004"),
        (6, "E1-005"),
        (7, "E2-038"),
        (8, "E2-039"),
        (9, "E2-040"),
        (11, "E4-261"),
        (12, "E4-262"),
        (13, "E4-263"),
        (14, "E4-264"),
    ]
    .iter()
    .map(|(n, c)| (id(*n), c.to_string()))
    .collect();
    assert_eq!(codes, want, "codes per job id, in folder order; the draft has none");
    assert_eq!((report.jobs, report.coded, report.drafts, report.new_codes.len()), (14, 13, 1, 10));

    let mut xyz: Vec<String> = std::fs::read_dir(root.join("SI_geometries")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    xyz.sort();
    let want_xyz = [(2, "E1-001_ester-opt"), (3, "E1-002_ts1-optts"), (4, "E1-003_ester-constrained"), (6, "E1-005_copt-ester"), (11, "E4-261_staryi-opt")];
    assert_eq!(xyz, want_xyz.iter().map(|(n, stem)| format!("{stem}_{}.xyz", id(*n))).collect::<Vec<_>>(), "exactly the qualifying jobs");
    let line2 = |name: &str| std::fs::read_to_string(root.join("SI_geometries").join(name)).unwrap().lines().nth(1).unwrap().to_string();
    assert!(line2(&xyz[1]).contains("kind=ts constrained=false"), "{}", line2(&xyz[1]));
    assert!(line2(&xyz[2]).contains("kind=min constrained=true"), "{}", line2(&xyz[2]));

    let by_id = |n: u32| rows.iter().find(|r| r[1] == id(n)).unwrap().clone();
    for (n, what) in [(8, "live"), (9, "dirless")] {
        let row = by_id(n);
        assert_eq!((row[17].as_str(), row[18].as_str()), ("", ""), "[ctl:live_no_dir] a {what} job has no path and no files");
    }
    let job_dirs: Vec<String> = walk_dirs(&root).into_iter().filter(|d| d.contains('_')).collect();
    assert!(!job_dirs.iter().any(|d| d.contains(&id(8)[..8]) || d.contains(&id(9)[..8]) || d.contains(&id(10)[..8])), "[ctl:live_no_dir] {job_dirs:?}");
    assert_eq!(by_id(2)[17], format!("e1-minimumy-dikmana/E1-001_ester-opt_{}", &id(2)[..8]));
    assert_eq!(by_id(6)[17], format!("e1-minimumy-dikmana/kintsi/E1-005_copt-ester_{}", &id(6)[..8]));
    assert_eq!(by_id(13)[17], format!("e4-pereranzhuvannia/pereranzhuvannia/E4-263_irc_{}", &id(13)[..8]));
    assert_eq!(by_id(14)[17], format!("e4-pereranzhuvannia/pereranzhuvannia-2/E4-264_md_{}", &id(14)[..8]));
    assert_eq!(by_id(1)[17], format!("S-001_ohliad-sp_{}", &id(1)[..8]), "the root's own job sits in the root");
    assert_eq!(by_id(2)[18], "3", "input.inp, output.out, input.property.txt — not the .gbw, not scratch/");

    let readme = std::fs::read_to_string(root.join("README.txt")).unwrap();
    assert!(readme.contains("E4-262  old_parser_version"), "the stale SP is listed");
    assert!(!readme.contains("E4-261"), "[ctl:readme_stale] the stale job that qualified is not listed");
    assert_eq!(report.stale_without_geometry, ["E4-262"]);

    let manifest: crate::commands::si_export::manifest::ManifestV2 = serde_json::from_str(&std::fs::read_to_string(root.join("manifest.json")).unwrap()).unwrap();
    let draft = manifest.jobs.iter().find(|j| j.uuid == id(10)).unwrap();
    assert_eq!((draft.code.as_deref(), draft.exported_dir.as_deref()), (None, None));
    let live = manifest.jobs.iter().find(|j| j.uuid == id(8)).unwrap();
    assert!(live.files.skipped_live && live.exported_dir.is_none() && live.code.as_deref() == Some("E2-039"));
    let dirless = manifest.jobs.iter().find(|j| j.uuid == id(9)).unwrap();
    assert!(dirless.files.no_job_dir && !dirless.files.skipped_live);
    let copied = manifest.jobs.iter().find(|j| j.uuid == id(2)).unwrap();
    assert_eq!(copied.files.omitted, ["input.gbw", "scratch/"], "curated omissions and the subdirectory recorded");

    // A second export assigns nothing new and keeps every code.
    let again = lab.export(&sultones_request(true)).unwrap();
    assert!(again.new_codes.is_empty());
    assert_eq!(index_rows(Path::new(&again.export_dir))[1..].iter().map(|r| (r[1].clone(), r[0].clone())).collect::<Vec<_>>(), want);
}

/// Every directory under `root`, relative, `/`-separated.
fn walk_dirs(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            if entry.file_type().unwrap().is_dir() {
                out.push(entry.path().strip_prefix(root).unwrap().to_string_lossy().into_owned());
                stack.push(entry.path());
            }
        }
    }
    out
}

/// Item 10: every INDEX column, JOB_INFO value and xyz line 2 round-trips — a title that needs the
/// formula guard and quoting, a group with a comma, a two-line method, energies needing all 17
/// digits. NEGATIVE CONTROLS (writer mutations; each makes the post-condition fail the export → red
/// at `[ctl:si_writer]`, the message naming what differs): `E_Eh` written `{:.6}`; `method` from the
/// first `!` line only; `group` joined by `/`; the title not guarded; a record ended by LF; the xyz
/// coordinates scaled by 1.8897 (a Bohr conversion slipped into the writer).
#[test]
fn every_written_value_round_trips() {
    let lab = Lab::new("roundtrip");
    lab.group("g", "Study, part 1", None, "2026-11-01 00:00:00");
    lab.group("g2", "Stage, 2", Some("g"), "2026-11-01 00:00:01");
    let j = lab.job(1, "=1+1 \"quoted\", title", "parsed", "g2", "2026-12-01 10:00:00", "! r2SCAN-3c Opt\n%pal nprocs 4 end\n! Freq TightSCF\n", true);
    lab.results(&j, -1234.567_890_123_456_7, Some(0), Some(true), &WATER, PARSER_VERSION);
    let report = lab.export(&request("g", &[("g2", "T")], &["T"], false)).unwrap_or_else(|e| panic!("[ctl:si_writer] the export failed: {e:?}"));
    let rows = index_rows(Path::new(&report.export_dir));
    assert_eq!(rows[1][2], "'=1+1 \"quoted\", title");
    assert_eq!(rows[1][3], "Study, part 1 / Stage, 2");
    assert_eq!(rows[1][5], "r2SCAN-3c Opt Freq TightSCF");
    assert_eq!(rows[1][6], "-1234.5678901234567");
}

/// Both post-condition phases on one connection, as A2 ran them: the database side (N-MED-3), then
/// the files read back. (The command releases the lock between them; these tests hold a connection
/// throughout, which changes nothing they check.)
fn verify_si_export_conn(conn: &Connection, prepared: &Prepared, written: &Written) -> Result<ExportReport, AppError> {
    verify_si_db_side_conn(conn, prepared)?;
    verify_si_files(prepared, written)
}

/// Prepare and write an export of the bundle tree, ready for the post-condition.
fn prepared_and_written(lab: &Lab) -> (Prepared, Written) {
    let prepared = prepare_si_export_conn(&lab.conn(), &sultones_request(true)).unwrap();
    let written = write_si_export(&prepared, &lab.dest).unwrap();
    (prepared, written)
}

fn verify_message(lab: &Lab, prepared: &Prepared, written: &Written) -> String {
    match verify_si_export_conn(&lab.conn(), prepared, written) {
        Err(AppError::Internal(message)) => message,
        other => panic!("expected the post-condition to fail, got {other:?}"),
    }
}

/// The file post-conditions bite: each tampering of a written file — the demonstrated negative
/// control — fails the check that owns it, and the untampered export passes.
#[test]
fn the_file_post_conditions_catch_each_tampering() {
    let lab = Lab::new("tamper");
    sultones(&lab);
    let (prepared, written) = prepared_and_written(&lab);
    assert!(verify_si_export_conn(&lab.conn(), &prepared, &written).is_ok(), "the untampered export passes");

    type Tamper = fn(&Path, &Prepared);
    let tampers: [(&str, Tamper, &str); 7] = [
        ("LF line ends", |root, _| edit(&root.join("INDEX.csv"), |t| t.replace("\r\n", "\n")), "bare LF"),
        ("a rounded energy", |root, _| edit(&root.join("INDEX.csv"), |t| t.replace("-76.12345678901234", "-76.123457")), "column E_Eh"),
        ("a Bohr-scaled coordinate", |root, p| edit(&xyz_of(root, p, 2), |t| t.replace("0.75716099", "1.43080617")), "atom 2"),
        ("an extra xyz", |root, _| std::fs::write(root.join("SI_geometries").join("extra.xyz"), "1\nx\nH 0 0 0\n").unwrap(), "extra.xyz"),
        ("a job directory removed", |root, p| std::fs::remove_dir_all(root.join(dir_of(p, 2))).unwrap(), "missing on disk"),
        ("a truncated artifact", |root, p| std::fs::write(root.join(dir_of(p, 3)).join("output.out"), "x").unwrap(), "output.out should hold"),
        ("a JOB_INFO value", |root, p| edit(&root.join(dir_of(p, 4)).join("JOB_INFO.txt"), |t| t.replace("constrained: true", "constrained: false")), "column constrained"),
    ];
    for (what, tamper, expect) in tampers {
        let (prepared, written) = prepared_and_written(&lab);
        tamper(&written.root, &prepared);
        let message = verify_message(&lab, &prepared, &written);
        assert!(message.contains(expect), "{what}: {message}");
    }
}

fn edit(path: &Path, change: impl Fn(&str) -> String) {
    let text = std::fs::read_to_string(path).unwrap();
    let changed = change(&text);
    assert_ne!(changed, text, "the tampering must change {}", path.display());
    std::fs::write(path, changed).unwrap();
}

fn dir_of(prepared: &Prepared, n: u32) -> String {
    prepared.facts.iter().find(|f| f.job_id == id(n)).and_then(|f| f.placement.dir()).unwrap().to_string()
}

fn xyz_of(root: &Path, prepared: &Prepared, n: u32) -> PathBuf {
    let (_, name) = prepared.facts.iter().find(|f| f.job_id == id(n)).and_then(|f| f.geometry.as_ref()).unwrap();
    root.join("SI_geometries").join(name)
}

/// N-MED-3: the files describe the snapshot; a job deleted, or its results re-parsed, while the copy
/// ran fails the export loudly. NEGATIVE CONTROL: skip `compare_db_side` → red at `[ctl:nmed3]`.
#[test]
fn a_database_change_during_the_copy_fails_the_export() {
    let changes: [(&str, &str); 2] = [
        ("deleted", "DELETE FROM jobs WHERE id = ?1"),
        ("re-parsed", "UPDATE results SET parsed_at = '2030-01-01 00:00:00' WHERE job_id = ?1"),
    ];
    for (what, sql) in changes {
        let lab = Lab::new("nmed3");
        sultones(&lab);
        let (prepared, written) = prepared_and_written(&lab);
        lab.conn().execute(sql, [id(6)]).unwrap();
        let result = verify_si_export_conn(&lab.conn(), &prepared, &written);
        assert!(
            matches!(&result, Err(AppError::Internal(m)) if m.contains("changed while the export was written") && m.contains(&id(6))),
            "[ctl:nmed3] job {what} during the copy: {result:?}"
        );
    }
}

/// Stale results are refused unless `allow_stale`, before any write: no code assigned, nothing under
/// the destination. NEGATIVE CONTROL: drop the refusal → red at `[ctl:stale_refusal]`.
#[test]
fn stale_results_are_refused_before_any_write() {
    let lab = Lab::new("stale");
    sultones(&lab);
    let before = lab.code_rows();
    let result = lab.export(&sultones_request(false));
    assert!(matches!(&result, Err(AppError::Invalid(m)) if m.contains(&id(11)) && m.contains(&id(12))), "[ctl:stale_refusal] {result:?}");
    assert_eq!(lab.code_rows(), before, "no code assigned");
    assert_eq!(std::fs::read_dir(&lab.dest).unwrap().count(), 0, "nothing written");
}

/// Both path guards refuse before anything is read or written: a destination inside the jobs root,
/// and one under the app data directory. NEGATIVE CONTROLS: drop either check from
/// `ExportGuards::check` → red at `[ctl:guard_jobs_root]` / `[ctl:guard_app_data]`.
#[test]
fn both_path_guards_refuse_before_any_write() {
    let lab = Lab::new("guards");
    sultones(&lab);
    let before = lab.code_rows();
    let inside_jobs = lab.jobs_root.join("sneaky");
    let inside_app = lab.guards.app_data_root.clone().unwrap().join("exports");
    for (dest, tag) in [(&inside_jobs, "[ctl:guard_jobs_root]"), (&inside_app, "[ctl:guard_app_data]")] {
        std::fs::create_dir_all(dest).unwrap();
        let result = export_group_si_with(&lab.db, &sultones_request(true), dest, &lab.guards, &|_| {});
        assert!(matches!(&result, Err(AppError::Internal(m)) if m.contains("refusing to export")), "{tag} {result:?}");
        assert_eq!(std::fs::read_dir(dest).unwrap().count(), 0, "{tag} nothing written");
        assert_eq!(lab.code_rows(), before, "{tag} no code assigned");
    }
}

/// A2's refusals of the prefix rule reach the command before any write (A1's core decides them): a
/// unit with uncoded jobs and no prefix.
#[test]
fn a_missing_prefix_is_refused_before_any_write() {
    let lab = Lab::new("prefix");
    sultones(&lab);
    let before = lab.code_rows();
    let result = lab.export(&request("g0", &[("g0", "S"), ("g1", "E1"), ("g4", "E4")], &["S"], true));
    assert!(matches!(&result, Err(AppError::Invalid(m)) if m.contains("E2 TS")), "{result:?}");
    assert_eq!((lab.code_rows(), std::fs::read_dir(&lab.dest).unwrap().count()), (before, 0));
}

/// The plan: one unit per top-level unit (the root first, for its direct jobs), the counts, the
/// proposal, and the stale jobs of the subtree in folder order. Read-only.
#[test]
fn the_plan_lists_units_and_stale_jobs() {
    let lab = Lab::new("plan");
    sultones(&lab);
    let before = lab.code_rows();
    let plan = si_export_plan_conn(&lab.conn(), "g0").unwrap();
    let units: Vec<(&str, usize, usize)> = plan.units.iter().map(|u| (u.unit_id.as_str(), u.codable, u.coded)).collect();
    assert_eq!(units, [("g0", 1, 0), ("g1", 5, 2), ("g2", 3, 0), ("g4", 4, 1)]);
    assert_eq!(plan.units[1].proposal.as_ref().map(|c| c.prefix.as_str()), Some("E1"));
    assert_eq!(plan.units[2].proposal.as_ref().map(|c| (c.prefix.as_str(), c.new)), Some(("E2", false)), "the reserved row makes E2 not new");
    let stale: Vec<(String, Option<String>)> = plan.stale.iter().map(|s| (s.job_id.clone(), s.code.clone())).collect();
    assert_eq!(stale, [(id(11), Some("E4-261".to_string())), (id(12), None)]);
    assert_eq!(lab.code_rows(), before, "read-only");
    assert!(matches!(si_export_plan_conn(&lab.conn(), "nope"), Err(AppError::NotFound(_))));
}

// --- Part B: the Part A verifier's findings ------------------------------------------------------

/// LOW-1 (Part A verifier): the "one xyz per qualifying job" check decides qualification again from
/// the snapshot's own rows (`qualifies`), so facts that gave an xyz to a job that does not qualify —
/// or none to one that does — fail the export. NEGATIVE CONTROL: drop the re-qualification loop in
/// `check_geometries` → red at `[ctl:xyz_requalify]` (and removing the `qualifying` gate in
/// `plan.rs`'s `job_facts` makes the bundle export fail at `[ctl:si_writer]`).
#[test]
fn an_xyz_for_a_job_that_does_not_qualify_fails_the_export() {
    let lab = Lab::new("requalify");
    sultones(&lab);
    let scan = |p: &mut Prepared| {
        let geometry = p.facts.iter().find(|f| f.job_id == id(2)).and_then(|f| f.geometry.clone()).unwrap();
        let f = p.facts.iter_mut().find(|f| f.job_id == id(5)).unwrap();
        f.geometry = Some((geometry.0, format!("E1-004_scan_{}.xyz", id(5))));
    };
    let opt = |p: &mut Prepared| p.facts.iter_mut().find(|f| f.job_id == id(2)).unwrap().geometry = None;
    let cases: [(&str, &dyn Fn(&mut Prepared), String); 2] = [
        ("a scan given an xyz", &scan, format!("job {} has an xyz, but by its stored result it does not qualify", id(5))),
        ("an opt given none", &opt, format!("job {} has no xyz, but by its stored result it does qualify", id(2))),
    ];
    for (what, change, expect) in cases {
        let mut prepared = prepare_si_export_conn(&lab.conn(), &sultones_request(true)).unwrap();
        change(&mut prepared);
        let written = write_si_export(&prepared, &lab.dest).unwrap();
        let got = verify_si_files(&prepared, &written);
        assert!(matches!(&got, Err(AppError::Internal(m)) if m.contains(&expect)), "[ctl:xyz_requalify] {what}: {got:?}");
    }
}

/// LOW-2 (Part A verifier): `manifest.json`'s `files.no_job_dir` and `results` values are checked
/// against the snapshot's own rows. NEGATIVE CONTROL: drop the `no_job_dir` check or
/// `check_manifest_results` from `check_manifest` → red at `[ctl:manifest_snapshot]`.
#[test]
fn the_manifest_is_checked_against_the_snapshot() {
    let lab = Lab::new("manifest");
    sultones(&lab);
    type Change = fn(&mut serde_json::Value);
    let tampers: [(&str, u32, Change, &str); 4] = [
        ("no_job_dir flipped on the dirless job", 9, |j| j["files"]["no_job_dir"] = false.into(), "files.no_job_dir is false"),
        ("G written as H", 2, |j| j["results"]["free_energy_g_eh"] = j["results"]["enthalpy_h_eh"].clone(), "results.free_energy_g_eh"),
        ("results dropped", 2, |j| j["results"] = serde_json::Value::Null, "results is null but the job has a results row"),
        ("temperature changed", 2, |j| j["results"]["temperature_k"] = 300.0.into(), "results.temperature_k"),
    ];
    for (what, n, change, expect) in tampers {
        let (prepared, written) = prepared_and_written(&lab);
        let path = written.root.join("manifest.json");
        let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let at = manifest["jobs"].as_array().unwrap().iter().position(|j| j["uuid"] == serde_json::Value::String(id(n))).unwrap();
        change(&mut manifest["jobs"][at]);
        std::fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
        let got = verify_si_export_conn(&lab.conn(), &prepared, &written);
        assert!(matches!(&got, Err(AppError::Internal(m)) if m.contains(expect)), "[ctl:manifest_snapshot] {what}: {got:?}");
    }
}

/// LOW-4 (Part A verifier): the integrity refusals (here an unreadable stored row) run before the
/// code assignment, so a refused export assigns no code and writes nothing. NEGATIVE CONTROL: remove
/// the `check_jobs` call from `prepare_si_export_conn` → `job_facts` still refuses, but after the
/// codes are assigned → red at `[ctl:integrity_first]`.
#[test]
fn a_job_the_files_cannot_describe_is_refused_before_any_code() {
    let lab = Lab::new("integrity");
    lab.group("g", "Study 7", None, "2026-11-01 00:00:00");
    let j = lab.job(1, "opt", "parsed", "g", "2026-12-01 10:00:00", "! Opt\n", true);
    lab.conn()
        .execute("INSERT INTO results (job_id, final_energy_eh, data_json, parser_version) VALUES (?1, -1.0, 'not json', ?2)", params![j, PARSER_VERSION])
        .unwrap();
    let got = lab.export(&request("g", &[("g", "E7")], &["E7"], true));
    assert!(matches!(&got, Err(AppError::Internal(m)) if m.contains(&id(1)) && m.contains("cannot be read")), "{got:?}");
    assert_eq!(lab.code_rows(), 0, "[ctl:integrity_first] a refused export assigns no code");
    assert_eq!(std::fs::read_dir(&lab.dest).unwrap().count(), 0, "nothing written");
}

// --- Part B: si_check_prefix ---------------------------------------------------------------------

/// Two projects: `R` (exported) with a fully coded sub-group `s1` (`E3`), a new sub-group `s2`, and a
/// stage `k` whose sub-groups are coded `E4`, each with a new job; `Other` holding `E1` and a
/// reserved `E8-004` (its job deleted).
fn two_projects(lab: &Lab) {
    lab.group("r", "Project R", None, "2026-11-01 00:00:00");
    lab.group("s1", "Stage 3", Some("r"), "2026-11-01 00:00:01");
    lab.group("s2", "Stage 3b", Some("r"), "2026-11-01 00:00:02");
    lab.group("k", "E4 stage", Some("r"), "2026-11-01 00:00:03");
    lab.group("k1", "K salts", Some("k"), "2026-11-01 00:00:04");
    lab.group("k2", "Solvent", Some("k"), "2026-11-01 00:00:05");
    lab.group("o", "Other", None, "2026-11-01 00:00:06");
    lab.group("o1", "Other stage", Some("o"), "2026-11-01 00:00:07");
    let t = |m: u32| format!("2026-12-01 10:{m:02}:00");
    for (n, group) in [(1, "s1"), (2, "s1"), (3, "s2"), (4, "k1"), (5, "k1"), (6, "k2"), (7, "k2"), (8, "o1")] {
        let j = lab.job(n, &format!("job {n}"), "parsed", group, &t(n), "! r2SCAN-3c\n", true);
        lab.results(&j, -1.0 - f64::from(n), None, None, &WATER, PARSER_VERSION);
    }
    let seed = format!(
        "code,job_id\r\nE3-001,{}\r\nE3-002,{}\r\nE4-001,{}\r\nE4-002,{}\r\nE1-001,{}\r\nE8-004,{}\r\n",
        id(1),
        id(2),
        id(4),
        id(6),
        id(8),
        id(99)
    );
    seed_conn(&lab.conn(), &seed, false).unwrap();
}

/// The export's answer for one unit and prefix of an export of `R` (the stage `k` given its own `E4`,
/// so only `unit`'s prefix decides): `Ok(())` if it proceeds, else its refusal text.
fn export_answer(lab: &Lab, unit: &str, prefix: &str, new: &[&str]) -> Result<(), String> {
    lab.export(&request("r", &[("k", "E4"), (unit, prefix)], new, true)).map(|_| ()).map_err(|e| e.to_string())
}

/// `si_check_prefix` gives the export's own answer on the same database state (ADR-021 B12 amendment,
/// Part B additions): the N-MED-1 case refused with the same text (naming the holder's code; the
/// check adds its group path), MED-1 (a) allowed, a reserved row's prefix allowed and not new, a
/// malformed input refused with the same text, an unknown unit an error in both. Read-only.
#[test]
fn the_typed_prefix_check_answers_as_the_export_does() {
    let lab = Lab::new("check");
    two_projects(&lab);
    let before = lab.code_rows();
    let check = |group: &str, unit: &str, typed: &str| si_check_prefix_conn(&lab.conn(), group, unit, typed);

    // N-MED-1: a new unit cannot take a fully coded sibling's prefix.
    let got = check("r", "s2", "e3").unwrap();
    assert_eq!((got.prefix.as_deref(), got.allowed, got.new), (Some("E3"), false, false));
    let holder = got.holder.clone().unwrap();
    assert_eq!((holder.job_id.as_str(), holder.code.as_str()), (id(1).as_str(), "E3-001"));
    assert_eq!(holder.group_path, ["Project R", "Stage 3"]);
    let refusal = got.refusal.clone().unwrap();
    assert!(refusal.contains("E3-001"), "the refusal names the holder's code: {refusal}");
    assert_eq!(export_answer(&lab, "s2", "e3", &[]), Err(format!("invalid input: {refusal}")), "the export refuses with the same text");
    assert_eq!(lab.code_rows(), before);

    // MED-1 (a): the stage exported alone — each sub-group holds E4 and continues it.
    let got = check("k", "k1", "E4").unwrap();
    assert_eq!((got.allowed, got.new, got.refusal.as_deref(), got.holder.as_ref()), (true, false, None, None));
    assert_eq!(lab.export(&request("k", &[("k1", "E4"), ("k2", "E4")], &[], true)).map(|r| r.new_codes.len()).map_err(|e| e.to_string()), Ok(2));

    // A reserved row holds nothing but keeps its numbering: E8 is allowed and not new.
    let got = check("r", "s2", "e8").unwrap();
    assert_eq!((got.prefix.as_deref(), got.allowed, got.new, got.holder.as_ref()), (Some("E8"), true, false, None));
    let report = lab.export(&request("r", &[("k", "E4"), ("s2", "e8")], &[], true)).unwrap();
    assert_eq!(report.new_codes.iter().map(|c| c.code.as_str()).collect::<Vec<_>>(), ["E8-005"], "no tick needed; numbering after the reserved row");

    // A malformed input: refused, with the export's own text.
    let got = check("r", "s2", "E-9").unwrap();
    assert_eq!((got.prefix.as_deref(), got.allowed), (None, false));
    let lab2 = Lab::new("check-malformed");
    two_projects(&lab2);
    assert_eq!(export_answer(&lab2, "s2", "E-9", &[]), Err(format!("invalid input: {}", got.refusal.unwrap())));

    // An unknown unit is an error in both.
    assert!(matches!(check("r", "nope", "E9"), Err(AppError::Invalid(m)) if m.contains("unknown export unit")));
    assert!(matches!(export_answer(&lab2, "nope", "E9", &["E9"]), Err(m) if m.contains("unknown export unit")));
    assert!(matches!(check("missing", "s2", "E9"), Err(AppError::NotFound(_))));
}

/// The state can change between the check and the export: the check allows a new `E5` for `s2`, then
/// a seed gives `E5` to a job of another project; the export re-validates in its own transaction and
/// refuses before any write. NEGATIVE CONTROL: make `plan_new_codes` skip the per-unit rule (the
/// export no longer re-validates what the check said) → the export proceeds → red at
/// `[ctl:export_revalidates]`.
#[test]
fn a_change_after_the_check_makes_the_export_refuse_before_any_write() {
    let lab = Lab::new("recheck");
    two_projects(&lab);
    let got = si_check_prefix_conn(&lab.conn(), "r", "s2", "E5").unwrap();
    assert_eq!((got.allowed, got.new), (true, true));

    let other = lab.job(9, "other study", "parsed", "o1", "2026-12-01 11:00:00", "! r2SCAN-3c\n", true);
    seed_conn(&lab.conn(), &format!("code,job_id\r\nE5-001,{other}\r\n"), false).unwrap();
    let before = lab.code_rows();
    let result = lab.export(&request("r", &[("k", "E4"), ("s2", "E5")], &["E5"], true));
    assert!(matches!(&result, Err(AppError::Invalid(m)) if m.contains("cannot take prefix E5") && m.contains("E5-001")), "[ctl:export_revalidates] {result:?}");
    assert_eq!(lab.code_rows(), before, "[ctl:export_revalidates] no code assigned");
    assert_eq!(std::fs::read_dir(&lab.dest).unwrap().count(), 0, "[ctl:export_revalidates] nothing written");
    let now = si_check_prefix_conn(&lab.conn(), "r", "s2", "E5").unwrap();
    assert_eq!((now.allowed, now.holder.map(|h| h.code)), (false, Some("E5-001".to_string())), "the check now agrees");
}

// --- Part B: the run flag and the lock scope -----------------------------------------------------

/// One SI run at a time: a second claim while one is held is refused with the SI message (not
/// queued); the flag is released when the guard drops, and when the run panics. The only test that
/// touches the real `SI_RUN_RUNNING`. (That both commands claim this one flag is pinned by
/// `both_si_commands_claim_the_shared_flag`.)
#[test]
fn a_second_si_run_is_refused_and_the_flag_is_released() {
    let first = claim_si_run().expect("the first run starts");
    match claim_si_run() {
        Err(AppError::Conflict(m)) => assert_eq!(m, SI_RUN_REFUSAL, "[ctl:si_run_once]"),
        Err(e) => panic!("[ctl:si_run_once] expected Conflict, got {e}"),
        Ok(_) => panic!("[ctl:si_run_once] a second SI run must be refused while one runs"),
    }
    drop(first);
    let panicked = std::panic::catch_unwind(|| {
        let _run = claim_si_run().expect("claimed after the first ended");
        panic!("a run that panics");
    });
    assert!(panicked.is_err());
    assert!(claim_si_run().is_ok(), "[ctl:si_run_once] released on drop and on panic");
}

/// The body of `pub async fn {name}` in `source`, up to the next top-level item.
fn async_command_body<'a>(source: &'a str, name: &str) -> &'a str {
    let start = source.find(&format!("pub async fn {name}(")).unwrap_or_else(|| panic!("no async command {name}"));
    let rest = &source[start..];
    let end = rest.find("\n}\n").map_or(rest.len(), |e| e + 2);
    &rest[..end]
}

/// Both SI commands are `async`, claim the one shared flag before they start, and run on a blocking
/// task — so an SI export refuses while a code import runs and the other way round. NEGATIVE CONTROL:
/// make `import_si_codes` claim its own flag (`BulkRunGuard::acquire_or(&OTHER, …)`) → red at
/// `[ctl:si_run_shared]`.
#[test]
fn both_si_commands_claim_the_shared_flag() {
    let export = async_command_body(include_str!("../si_export_run.rs"), "export_group_si");
    let seed = async_command_body(include_str!("../si_codes_store.rs"), "import_si_codes");
    for (name, body) in [("export_group_si", export), ("import_si_codes", seed)] {
        let claim = body.find("claim_si_run()?").unwrap_or_else(|| panic!("[ctl:si_run_shared] {name} does not claim the SI run flag"));
        let task = body.find("spawn_blocking").unwrap_or_else(|| panic!("{name} does not run on a blocking task"));
        assert!(claim < task, "[ctl:si_run_shared] {name} claims the flag before it starts the task");
        assert!(!body.contains("acquire"), "[ctl:si_run_shared] {name} claims no other flag");
    }
}

/// Lock scope (ADR-021 B12 amendment, Part B additions): the `DbState` lock is free while the files
/// are copied and while they are read back (the read-back compares with the snapshot, not the
/// database). NEGATIVE CONTROL: hold the lock across the read-back in `export_group_si_with` → red at
/// `[ctl:lock_free_readback]`.
#[test]
fn the_lock_is_free_during_the_copy_and_the_read_back() {
    let lab = Lab::new("lockscope");
    sultones(&lab);
    let seen = std::cell::RefCell::new(Vec::new());
    let observe = |phase: UnlockedPhase| seen.borrow_mut().push((phase, lab.db.0.try_lock().is_ok()));
    export_group_si_with(&lab.db, &sultones_request(true), &lab.dest, &lab.guards, &observe).unwrap();
    assert_eq!(seen.into_inner(), [(UnlockedPhase::Copy, true), (UnlockedPhase::ReadBack, true)], "[ctl:lock_free_readback]");
}
