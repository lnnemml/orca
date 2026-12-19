//! G1 Part A — the IRC derived sources `job:<id>/irc:F|B|TS` (ADR-029 Part I §1–§2, decisions E3,
//! E5, E6): the grammar, the stored verdict, the resolver's R4 reasons, the classifier's rule for a
//! non-converged end, P3, the bare-IRC refusal through `create_job` and `get_geometry`, and the mode
//! base of `lineage`. Every IRC job here is a real run (`tests/fixtures/irc/`, provenance in its
//! README) parsed by the real `results::parse_and_store`, so the stored `irc` verdict is the one the
//! app would store.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::Connection;

use super::classify::{
    classify_mcp_job, ClassifyInput, Disposition, GrantSnapshot, GrantStatus, IrcAbsence, IrcEndStatus, MemoryVerdict,
    ProposedReason, RefusedReason, ResolvedSource, SourceKind, SourceProblem, Target,
};
use super::create_job::{run_create_job, CreateJobArgs, Outcome};
use super::create_job_test_support::{FakeStepB, Hand, World};
use super::header::parse_header;
use super::resolve::{resolve_db_conn, IrcFrame, ResolveError, SourceRef};
use super::signature::MethodSignature;
use super::test_db::TestDb;
use crate::lineage::{stamp_for, LineageRef, SourceStamp};
use crate::parse::irc::{IrcDirection, IrcEndVerdict, IrcSummary};
use crate::parse::xyz::XyzFile;
use crate::results::{parse_and_store, read_job_results, ParseOutcome, PARSER_VERSION};

fn fixture(case: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/irc").join(case)
}

/// The probe's `ts.xyz` rows as the inline `* xyz` block the app writes (the probes ran
/// `* xyzfile 0 1 ts.xyz`; the app's inputs carry their coordinates inline).
fn inline_input(case: &str, header: &str) -> String {
    let (elements, xyz) = XyzFile::from_path(&fixture(case).join("ts.xyz")).unwrap().first_frame().unwrap();
    let rows: Vec<String> = elements.iter().zip(&xyz).map(|(e, x)| format!("{e} {:.14} {:.14} {:.14}", x[0], x[1], x[2])).collect();
    format!("{header}* xyz 0 1\n{}\n*\n", rows.join("\n"))
}

/// The input each fixture's job ran (`input.inp`, verbatim where it carries its coordinates inline).
fn input_of_case(case: &str) -> String {
    match case {
        "p1c-h2co-irc" => inline_input(case, "! XTB IRC\n%pal nprocs 1 end\n"),
        _ => std::fs::read_to_string(fixture(case).join("input.inp")).unwrap(),
    }
}

/// A job row `id` running `input`, its dir filled with the fixture `case`'s files, parsed by the real
/// `parse_and_store` and marked `parsed`. Returns the job dir.
fn parsed_job(conn: &Connection, root: &Path, id: &str, case: &str, input: &str) -> PathBuf {
    let dir = root.join("jobs").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    crate::lineage::tests::copy_files(&fixture(case), &dir);
    conn.execute(
        "INSERT INTO jobs (id, title, input_content, status, job_dir) VALUES (?1, 't', ?2, 'completed', ?3)",
        rusqlite::params![id, input, dir.to_str().unwrap()],
    )
    .unwrap();
    let outcome = parse_and_store(conn, id, dir.to_str().unwrap(), input);
    assert!(matches!(outcome, ParseOutcome::Parsed), "{case}: {outcome:?}");
    conn.execute("UPDATE jobs SET status = 'parsed' WHERE id = ?1", [id]).unwrap();
    dir
}

fn irc_job(db: &TestDb, id: &str, case: &str) -> PathBuf {
    parsed_job(&db.conn, &db.dir, id, case, &input_of_case(case))
}

fn resolve(db: &TestDb, reference: &str) -> Result<ResolvedSource, ResolveError> {
    resolve_db_conn(&db.conn, &SourceRef::parse(reference)?, reference)
}

/// The named R4 problem a reference resolves to; panics on success or on an unnamed error.
fn problem(db: &TestDb, reference: &str) -> SourceProblem {
    match resolve(db, reference) {
        Err(ResolveError::Problem(p)) => p,
        other => panic!("{reference}: expected a named R4 problem, got {other:?}"),
    }
}

/// The classifier on `source` for `header`, under a covering grant at `level` on this machine.
fn classify(header: &str, level: &str, source: &Result<ResolvedSource, ResolveError>) -> Disposition {
    let h = parse_header(header);
    let grant = GrantSnapshot {
        status: GrantStatus::Active,
        targets: vec![Target::Local],
        levels: vec![MethodSignature::of_input(level)],
        charged_jobs: 0,
        max_jobs: 10,
        in_flight: 0,
        max_in_flight: 2,
    };
    classify_mcp_job(&ClassifyInput {
        header: &h,
        source,
        target: &Target::Local,
        memory: MemoryVerdict::Fits,
        grant: Some(&grant),
        open_proposals: 0,
    })
}

/// The last frame of a fixture trajectory, `(elements, Å)`.
fn last_frame(case: &str, d: IrcDirection) -> (Vec<String>, Vec<[f64; 3]>) {
    let frames = XyzFile::from_path(&fixture(case).join(d.trj_file_name())).unwrap().frames_witness();
    let (e, x, _) = frames.last().unwrap().clone();
    (e, x)
}

fn geometry_of(src: &ResolvedSource) -> (Vec<String>, Vec<[f64; 3]>) {
    (src.atoms.iter().map(|a| a.element.clone()).collect(), src.atoms.iter().map(|a| [a.x_ang, a.y_ang, a.z_ang]).collect())
}

// ───────────────────────────── the grammar (§1) ─────────────────────────────

/// `irc:F`, `irc:B`, `irc:TS` parse, format back through lineage's one formatter, and round-trip
/// `parse_canonical`; the job id is the ref's. Any other spelling is refused, with the canonical one
/// as the hint — the input is never normalised.
#[test]
fn the_irc_forms_are_canonical_text_only() {
    for (text, end) in [("job:a1/irc:F", IrcFrame::F), ("job:a1/irc:B", IrcFrame::B), ("job:a1/irc:TS", IrcFrame::Ts)] {
        let r = SourceRef::parse(text).unwrap();
        assert_eq!(r, SourceRef::Irc { id: "a1".into(), end });
        let l = LineageRef::Mcp(r);
        assert_eq!(l.to_string(), text);
        assert_eq!(LineageRef::parse_canonical(text).unwrap(), l);
        assert_eq!(l.source_job_id(), Some("a1"));
        assert_eq!(SourceStamp::recorded(&l).unwrap(), SourceStamp::Recorded { source_ref: text.into(), source_job_id: Some("a1".into()) });
    }
    for (bad, hint) in [
        ("job:a/irc:f", "write `irc:F`"),
        ("job:a/irc:b", "write `irc:B`"),
        ("job:a/irc:ts", "write `irc:TS`"),
        ("job:a/irc:Ts", "write `irc:TS`"),
        ("job:a/irc:", "`irc:F`, `irc:B` or `irc:TS`"),
        ("job:a/irc:FB", "`irc:F`, `irc:B` or `irc:TS`"),
        ("job:a/irc: F", "`irc:F`, `irc:B` or `irc:TS`"),
        ("job:a/irc:0", "`irc:F`, `irc:B` or `irc:TS`"),
        ("job:a/irc:forward", "`irc:F`, `irc:B` or `irc:TS`"),
    ] {
        let err = SourceRef::parse(bad).expect_err(bad);
        assert!(err.contains(hint), "{bad}: {err}");
        assert!(LineageRef::parse_canonical(bad).is_err(), "{bad}");
    }
}

// ───────────────────────────── the stored verdict (§2) ─────────────────────────────

/// A v8 parse of an IRC job stores both directions' verdicts, always `Some`: HCOH F converged / B
/// MaxIter; the one-direction DFT run F converged / B absent; a run whose output has no heading
/// Absent / Absent. A job that is not an IRC stores `None`, and so does an IRC job whose output could
/// not be read (never a fabricated verdict).
#[test]
fn a_v8_parse_stores_the_irc_verdict_of_an_irc_job() {
    use IrcEndVerdict::*;
    let db = TestDb::new("irc-parse");
    let stored = |id: &str| read_job_results(&db.conn, id).unwrap().unwrap();
    // The verdicts alone: from v9 the stored summary also carries each end's detail (tested in
    // `a_v9_parse_stores_each_irc_end_detail`).
    let verdicts = |id: &str| stored(id).irc.map(|s| IrcSummary::verdicts(s.forward, s.backward));
    irc_job(&db, "hcoh", "p1c-h2co-irc");
    irc_job(&db, "fwd", "dft-a7ae475b");
    irc_job(&db, "both", "dft-71eb295a");
    irc_job(&db, "optts", "p1e-hcn-optts-irc");
    assert_eq!(PARSER_VERSION, 9);
    assert_eq!(stored("hcoh").parser_version, 9);
    assert_eq!(verdicts("hcoh"), Some(IrcSummary::verdicts(Converged, MaxIterations)));
    assert_eq!(verdicts("fwd"), Some(IrcSummary::verdicts(Converged, Absent)));
    assert_eq!(verdicts("both"), Some(IrcSummary::verdicts(Converged, MaxIterations)));
    assert_eq!(verdicts("optts"), Some(IrcSummary::verdicts(Converged, Converged)));
    assert_eq!(stored("optts").converged, Some(true), "the OptTS of `! OptTS IRC` converged");
    assert_eq!(stored("hcoh").converged, None, "a plain IRC has no optimization verdict");

    // No heading at all: Absent / Absent, still Some.
    let dir = parsed_job(&db.conn, &db.dir, "silent", "p1c-h2co-irc", &input_of_case("p1c-h2co-irc"));
    std::fs::write(dir.join("output.out"), "no IRC heading here\n").unwrap();
    assert!(matches!(parse_and_store(&db.conn, "silent", dir.to_str().unwrap(), &input_of_case("p1c-h2co-irc")), ParseOutcome::Parsed));
    assert_eq!(verdicts("silent"), Some(IrcSummary::verdicts(Absent, Absent)));

    // The same files under a non-IRC input: no verdict stored.
    parsed_job(&db.conn, &db.dir, "plain", "p1c-h2co-irc", &inline_input("p1c-h2co-irc", "! XTB\n"));
    assert_eq!(stored("plain").irc, None);

    // An IRC job whose output.out is gone: the verdict could not be read, so it is None.
    let dir = parsed_job(&db.conn, &db.dir, "noout", "p1c-h2co-irc", &input_of_case("p1c-h2co-irc"));
    std::fs::remove_file(dir.join("output.out")).unwrap();
    assert!(matches!(parse_and_store(&db.conn, "noout", dir.to_str().unwrap(), &input_of_case("p1c-h2co-irc")), ParseOutcome::Parsed));
    assert_eq!(stored("noout").irc, None);
}

// ───────────────────────────── the end's detail (§2a, G1d) ─────────────────────────────

/// A v9 parse stores each IRC end's detail from the `IRC PATH SUMMARY` block, through the real
/// `parse_and_store`: both ends of the r2SCAN-3c run (B 20 frames, −1.7033 kcal/mol at ORCA's
/// 627.508; F 19 frames, −8.6143), the forward-only run's F end with its B detail `None` and no IRC
/// warning at all (ADR-029 E12: the `Absent` verdict says "not run"; NEGATIVE CONTROL
/// `ctl:absent_warn`). A trajectory that cannot be read leaves the details `None` with a
/// warning and the job still `Parsed`; a non-IRC job gets no IRC warning.
#[test]
fn a_v9_parse_stores_each_irc_end_detail() {
    use crate::parse::irc::path_summary::BLOCK_WARNING_PREFIX;
    let db = TestDb::new("irc-detail");
    let stored = |id: &str| read_job_results(&db.conn, id).unwrap().unwrap();
    let is_irc_warning = |w: &String| w.starts_with("IRC end detail (");
    irc_job(&db, "both", "dft-71eb295a");
    irc_job(&db, "fwd", "dft-a7ae475b");

    let both = stored("both");
    let irc = both.irc.unwrap();
    let (b, f) = (irc.backward_detail.unwrap(), irc.forward_detail.unwrap());
    assert_eq!((b.frames, f.frames), (20, 19));
    assert!((b.end_minus_ts_eh - (-1048.824085 - -1048.821370)).abs() < 1e-9);
    assert!((b.end_minus_ts_eh * 627.508 - -1.703300).abs() < 1e-3);
    assert!((f.end_minus_ts_eh * 627.508 - -8.614264).abs() < 1e-3);
    assert_eq!((b.max_grad_eh_per_bohr, b.rms_grad_eh_per_bohr), (0.003272, 0.000549));
    assert!(!both.parse_warnings.iter().any(is_irc_warning), "{:?}", both.parse_warnings);

    let fwd = stored("fwd");
    let irc = fwd.irc.unwrap();
    assert_eq!(irc.backward_detail, None);
    let f = irc.forward_detail.unwrap();
    assert_eq!((f.frames, f.max_grad_eh_per_bohr, f.rms_grad_eh_per_bohr), (6, 0.001560, 0.000473));
    assert!((f.end_minus_ts_eh * 627.508 - -1.377478).abs() < 1e-3);
    assert_eq!(irc.backward, IrcEndVerdict::Absent, "the verdict records that B did not run");
    assert!(!fwd.parse_warnings.iter().any(|w| w.contains("IRC end detail")), "[ctl:absent_warn] E12: {:?}", fwd.parse_warnings);

    // A trajectory that is not an xyz the tokenizer reads to its end: details None, a warning, Parsed.
    let dir = irc_job(&db, "cut", "dft-71eb295a");
    let trj = dir.join(IrcDirection::B.trj_file_name());
    let text = std::fs::read_to_string(&trj).unwrap();
    std::fs::write(&trj, format!("{text}not a frame\n")).unwrap();
    let input = input_of_case("dft-71eb295a");
    assert!(matches!(parse_and_store(&db.conn, "cut", dir.to_str().unwrap(), &input), ParseOutcome::Parsed));
    let cut = stored("cut");
    let irc = cut.irc.unwrap();
    assert_eq!((irc.forward_detail, irc.backward_detail), (None, None));
    assert_eq!((irc.forward, irc.backward), (IrcEndVerdict::Converged, IrcEndVerdict::MaxIterations), "the verdicts are kept");
    let warnings: Vec<&String> = cut.parse_warnings.iter().filter(|w| is_irc_warning(w)).collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings.iter().all(|w| w.contains("`input_IRC_B_trj.xyz` could not be read")), "{warnings:?}");

    // An output with no block: one block-level warning, both None.
    let dir = irc_job(&db, "noblock", "dft-71eb295a");
    let out = std::fs::read_to_string(dir.join("output.out")).unwrap();
    let cut_at = out.find("IRC PATH SUMMARY").unwrap();
    std::fs::write(dir.join("output.out"), &out[..cut_at]).unwrap();
    assert!(matches!(parse_and_store(&db.conn, "noblock", dir.to_str().unwrap(), &input), ParseOutcome::Parsed));
    let noblock = stored("noblock");
    assert_eq!(noblock.irc.map(|s| (s.forward_detail, s.backward_detail)), Some((None, None)));
    let warnings: Vec<&String> = noblock.parse_warnings.iter().filter(|w| is_irc_warning(w)).collect();
    assert_eq!(warnings, vec![&format!("{BLOCK_WARNING_PREFIX}expected exactly one `IRC PATH SUMMARY` block, found 0")]);

    // The same files under a non-IRC input: no IRC summary, no IRC warning.
    parsed_job(&db.conn, &db.dir, "plain", "p1c-h2co-irc", &inline_input("p1c-h2co-irc", "! XTB\n"));
    assert!(!stored("plain").parse_warnings.iter().any(is_irc_warning));
}

// ───────────────────────────── the resolution rules (§2) ─────────────────────────────

/// `irc:F` / `irc:B` resolve to the LAST frame of their trajectory, kind `IrcEnd`, with the stored
/// verdict and **no** `converged` / `opt_signature` — on the xTB probe and on both DFT runs.
#[test]
fn an_irc_end_is_the_last_trajectory_frame_with_its_verdict() {
    use IrcEndVerdict::*;
    let db = TestDb::new("irc-ends");
    irc_job(&db, "hcoh", "p1c-h2co-irc");
    irc_job(&db, "both", "dft-71eb295a");
    irc_job(&db, "fwd", "dft-a7ae475b");
    let cases = [
        ("hcoh", "p1c-h2co-irc", IrcDirection::F, Converged),
        ("hcoh", "p1c-h2co-irc", IrcDirection::B, MaxIterations),
        ("both", "dft-71eb295a", IrcDirection::F, Converged),
        ("both", "dft-71eb295a", IrcDirection::B, MaxIterations),
        ("fwd", "dft-a7ae475b", IrcDirection::F, Converged),
    ];
    for (id, case, d, verdict) in cases {
        let reference = format!("job:{id}/irc:{}", d.letter());
        let src = resolve(&db, &reference).unwrap_or_else(|e| panic!("{reference}: {e}"));
        assert_eq!(src.kind, SourceKind::IrcEnd);
        assert_eq!(geometry_of(&src), last_frame(case, d), "{reference}: the last trajectory frame");
        assert_eq!(src.irc_end, Some(IrcEndStatus { end: d, verdict }));
        assert_eq!((src.terminal_success, src.converged, src.opt_signature.clone()), (Some(true), None, None), "{reference}");
    }
}

/// `irc:TS` is the job's `final_geometry`, kind `IrcTs`, with the job's own `converged` and
/// `opt_signature`, exactly as `job:` gives them: on a plain `! IRC` (the input TS) and on
/// `! OptTS IRC` (the optimized TS, not the input guess).
#[test]
fn irc_ts_is_the_final_geometry_on_irc_and_on_optts_irc() {
    let db = TestDb::new("irc-ts");
    irc_job(&db, "hcoh", "p1c-h2co-irc");
    irc_job(&db, "optts", "p1e-hcn-optts-irc");
    for (id, converged, sig) in [("hcoh", None, None), ("optts", Some(true), Some(MethodSignature::of_input("! XTB\n")))] {
        let src = resolve(&db, &format!("job:{id}/irc:TS")).unwrap();
        let g = read_job_results(&db.conn, id).unwrap().unwrap().final_geometry;
        assert_eq!(src.kind, SourceKind::IrcTs);
        assert_eq!(geometry_of(&src), (g.elements, g.xyz_angstrom), "{id}: final_geometry");
        assert_eq!((src.converged, src.opt_signature.clone(), src.irc_end), (converged, sig, None), "{id}");
    }
    // The optimized TS is not the input guess (C 0 0 0 / N 1.17 0 0 / H 0.9 1.1 0).
    let ts = resolve(&db, "job:optts/irc:TS").unwrap();
    assert!((ts.atoms[2].x_ang - 0.9).abs() > 0.01, "{:?}", ts.atoms[2]);
}

/// A bare `job:<IRC id>` names none of the three geometries and is refused (E3), with the hint, by
/// the resolver every caller shares. NEGATIVE CONTROL (`ctl:bare`): remove the `IrcNeedsFrame` arm in
/// `resolve_db_conn` → the TS is served → red.
#[test]
fn a_bare_irc_job_is_refused_with_the_three_forms() {
    let db = TestDb::new("irc-bare");
    irc_job(&db, "hcoh", "p1c-h2co-irc");
    assert_eq!(problem(&db, "job:hcoh"), SourceProblem::IrcNeedsFrame { id: "hcoh".into() }, "[ctl:bare]");
    let m = RefusedReason::Source(SourceProblem::IrcNeedsFrame { id: "hcoh".into() }).message();
    assert!(m.contains("an IRC job has three geometries") && m.contains("`job:hcoh/irc:F`") && m.contains("`job:hcoh/irc:TS`"), "{m}");
    // The read tool refuses with that text.
    let err = super::tools::geometry::get_geometry(&db.conn, "job:hcoh").expect_err("[ctl:bare] get_geometry must refuse");
    assert!(err.to_string().contains("an IRC job has three geometries"), "{err}");
    // And lineage records no source for it, with the reason (`create_neb_job` from an IRC job).
    let input = inline_input("p1c-h2co-irc", "! XTB Opt\n");
    match stamp_for(&db.conn, &LineageRef::parse_canonical("job:hcoh").unwrap(), &input).unwrap() {
        SourceStamp::Unrecorded { note } => assert!(note.contains("three geometries"), "{note}"),
        other => panic!("expected Unrecorded, got {other:?}"),
    }
    // A Recorded stamp for an end whose coordinates the input carries.
    let (e, x) = last_frame("p1c-h2co-irc", IrcDirection::F);
    let rows: Vec<String> = e.iter().zip(&x).map(|(e, x)| format!("{e} {:.8} {:.8} {:.8}", x[0], x[1], x[2])).collect();
    let end_input = format!("! XTB Opt\n* xyz 0 1\n{}\n*\n", rows.join("\n"));
    assert_eq!(
        stamp_for(&db.conn, &LineageRef::parse_canonical("job:hcoh/irc:F").unwrap(), &end_input).unwrap(),
        SourceStamp::Recorded { source_ref: "job:hcoh/irc:F".into(), source_job_id: Some("hcoh".into()) }
    );
}

/// The same refusal through the whole `create_job` call: REFUSED, R4, the hint, nothing created. An
/// `irc:F` source of the same job, at the granted level with an Opt, is SUBMITTED and records
/// `job:<id>/irc:F` as its source.
#[test]
fn create_job_refuses_a_bare_irc_job_and_takes_a_named_end() {
    let w = World::new("irc-cj", 2);
    parsed_job(&w.db.conn, &w.db.dir, "hcoh", "p1c-h2co-irc", &input_of_case("p1c-h2co-irc"));
    let step_b = Arc::new(FakeStepB::new(w.state.clone(), Hand::Over));
    let run = |source: &str| {
        run_create_job(&w.env(step_b.clone()), CreateJobArgs { source: source.into(), ..w.args() }).unwrap()
    };
    let refused = run("job:hcoh");
    assert_eq!(refused.disposition, Outcome::Refused, "[ctl:bare] {refused:?}");
    assert_eq!(refused.reasons.iter().map(|r| r.row.as_str()).collect::<Vec<_>>(), ["R4"]);
    assert!(refused.reasons[0].message.contains("an IRC job has three geometries"), "{:?}", refused.reasons);
    assert!(w.mcp_jobs().is_empty());

    let taken = run("job:hcoh/irc:F");
    assert_eq!(taken.disposition, Outcome::Submitted, "{taken:?}");
    let id = taken.job_id.unwrap();
    let stamp: (Option<String>, Option<String>) = w
        .db
        .conn
        .query_row("SELECT source_ref, source_job_id FROM jobs WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!(stamp, (Some("job:hcoh/irc:F".into()), Some("hcoh".into())));
}

/// An end ORCA stopped at MaxIter is a source only for an Opt-family job: `irc:B` of HCOH under a
/// `Freq` header is R4 `IrcEndNotConverged`; under an `Opt` header it is admitted. NEGATIVE CONTROL
/// (`ctl:optfamily`): drop the `IrcEndNotConverged` rule in `classify::source_rows` → the Freq is
/// admitted (PROPOSED by P3 only) → red.
#[test]
fn a_max_iterations_end_is_a_source_only_for_an_opt_family_job() {
    let db = TestDb::new("irc-maxiter");
    irc_job(&db, "hcoh", "p1c-h2co-irc");
    let b = resolve(&db, "job:hcoh/irc:B");
    assert_eq!(b.as_ref().unwrap().irc_end, Some(IrcEndStatus { end: IrcDirection::B, verdict: IrcEndVerdict::MaxIterations }));
    let level = "! r2SCAN-3c\n";
    let not_converged =
        RefusedReason::Source(SourceProblem::IrcEndNotConverged { end: IrcDirection::B, verdict: IrcEndVerdict::MaxIterations });
    assert_eq!(classify("! r2SCAN-3c Freq\n", level, &b), Disposition::Refused(vec![not_converged.clone()]), "[ctl:optfamily]");
    assert!(not_converged.message().contains("maximum number of iterations"), "{}", not_converged.message());
    for header in ["! r2SCAN-3c Opt\n", "! r2SCAN-3c TightOpt Freq\n"] {
        assert_eq!(classify(header, level, &b), Disposition::Submitted, "{header}");
    }
    // The converged F end is a source for a Freq as far as R4 goes (P3 still applies, below).
    let f = resolve(&db, "job:hcoh/irc:F");
    assert_eq!(classify("! r2SCAN-3c Freq\n", level, &f), Disposition::Proposed(vec![ProposedReason::FreqWithoutConvergedOpt]));
    // An `Unknown` end is treated as MaxIterations; an `Absent` one is refused whatever the header.
    for (verdict, header, want) in [
        (IrcEndVerdict::Unknown, "! r2SCAN-3c SP\n", Some(SourceProblem::IrcEndNotConverged { end: IrcDirection::B, verdict: IrcEndVerdict::Unknown })),
        (IrcEndVerdict::Unknown, "! r2SCAN-3c Opt\n", None),
        (IrcEndVerdict::Absent, "! r2SCAN-3c Opt\n", Some(SourceProblem::IrcEndAbsent { end: IrcDirection::B, why: IrcAbsence::NotRun })),
    ] {
        let src = Ok(ResolvedSource { irc_end: Some(IrcEndStatus { end: IrcDirection::B, verdict }), ..b.clone().unwrap() });
        let got = classify(header, level, &src);
        match want {
            Some(p) => assert_eq!(got, Disposition::Refused(vec![RefusedReason::Source(p)]), "{verdict:?} {header}"),
            None => assert_eq!(got, Disposition::Submitted, "{verdict:?} {header}"),
        }
    }
}

/// P3 is preserved (ADR-029 §1): an IRC end is not the stationary point of the job's OptTS, so a
/// Freq from `irc:F` of `! OptTS IRC` is PROPOSED by P3 under a grant at the matching level, while
/// `irc:TS` of the same job — the converged OptTS geometry, as `job:` — is SUBMITTED. NEGATIVE
/// CONTROL (`ctl:p3`): let `SourceKind::takes_job_verdict` include `IrcEnd` (copy the `Job` branch's
/// `converged` / `opt_signature` into an IRC end) → `irc:F` is SUBMITTED → red.
#[test]
fn a_freq_from_an_irc_end_is_p3_even_under_a_matching_grant() {
    let db = TestDb::new("irc-p3");
    irc_job(&db, "optts", "p1e-hcn-optts-irc");
    let f = resolve(&db, "job:optts/irc:F");
    assert_eq!(f.as_ref().unwrap().irc_end, Some(IrcEndStatus { end: IrcDirection::F, verdict: IrcEndVerdict::Converged }));
    assert_eq!((f.as_ref().unwrap().converged, f.as_ref().unwrap().opt_signature.clone()), (None, None), "[ctl:p3]");
    assert_eq!(classify("! XTB Freq\n", "! XTB\n", &f), Disposition::Proposed(vec![ProposedReason::FreqWithoutConvergedOpt]), "[ctl:p3]");
    let ts = resolve(&db, "job:optts/irc:TS");
    assert_eq!(classify("! XTB Freq\n", "! XTB\n", &ts), Disposition::Submitted);
}

/// `irc:*` on a job that is not an IRC run is R4 `NotAnIrcJob`, naming the form.
#[test]
fn an_irc_form_on_a_non_irc_job_is_refused() {
    let db = TestDb::new("irc-not");
    parsed_job(&db.conn, &db.dir, "plain", "p1c-h2co-irc", &inline_input("p1c-h2co-irc", "! XTB\n"));
    for end in [IrcFrame::F, IrcFrame::B, IrcFrame::Ts] {
        let p = problem(&db, &format!("job:plain/irc:{}", end.text()));
        assert_eq!(p, SourceProblem::NotAnIrcJob { form: end });
        assert!(RefusedReason::Source(p).message().contains(&format!("`irc:{}`", end.text())));
    }
    assert!(resolve(&db, "job:plain").is_ok(), "the job itself still resolves");
}

/// An IRC job with no stored verdict is R4 `IrcVerdictMissing`, its text from the stored parser
/// version — before v8 "re-parse this job", from v8 on "could not be read at parse" — and it is
/// checked before any end-specific reason (here the job dir has no trajectory at all).
#[test]
fn an_irc_job_with_no_stored_verdict_is_refused_by_parser_version() {
    let db = TestDb::new("irc-missing");
    let input = input_of_case("p1c-h2co-irc");
    let g = crate::parse::irc::tests::ts_of_property(&fixture("p1c-h2co-irc"));
    for (id, version) in [("v7", 7u32), ("v8", 8)] {
        let geometry = serde_json::json!({ "elements": g.0, "xyz_angstrom": g.1 });
        let results = serde_json::json!({
            "parser_version": version, "charges": [], "final_geometry": geometry, "unknown_blocks": [], "converged": null,
        });
        crate::lineage::tests::job(&db, id, "parsed", &input, Some(results));
    }
    let v7 = problem(&db, "job:v7/irc:F");
    assert_eq!(v7, SourceProblem::IrcVerdictMissing { parser_version: 7 });
    assert!(RefusedReason::Source(v7).message().contains("parsed before v8 — re-parse this job"));
    let v8 = problem(&db, "job:v8/irc:B");
    assert_eq!(v8, SourceProblem::IrcVerdictMissing { parser_version: 8 });
    assert!(RefusedReason::Source(v8).message().contains("its output could not be read at parse"));
    // `irc:TS` needs no verdict: it is the stored final geometry.
    assert!(resolve(&db, "job:v7/irc:TS").is_ok());
}

/// A direction that did not run (the one-direction DFT job's B) and a direction whose trajectory is
/// not in the job dir are R4 `IrcEndAbsent`, each with its reason.
#[test]
fn an_absent_irc_end_is_refused() {
    let db = TestDb::new("irc-absent");
    irc_job(&db, "fwd", "dft-a7ae475b");
    let p = problem(&db, "job:fwd/irc:B");
    assert_eq!(p, SourceProblem::IrcEndAbsent { end: IrcDirection::B, why: IrcAbsence::NotRun });
    assert!(RefusedReason::Source(p).message().contains("no `BACKWARD IRC` heading"));
    let dir = irc_job(&db, "hcoh", "p1c-h2co-irc");
    std::fs::remove_file(dir.join("input_IRC_B_trj.xyz")).unwrap();
    let p = problem(&db, "job:hcoh/irc:B");
    assert_eq!(p, SourceProblem::IrcEndAbsent { end: IrcDirection::B, why: IrcAbsence::NoTrajectory });
    assert!(RefusedReason::Source(p).message().contains("input_IRC_B_trj.xyz"));
}

/// The unit witness through the resolver: a trajectory written in Bohr (the real file ×1.889) is R4
/// `IrcUnitCheck`, the ratio held as text, the message naming the Bohr↔Å signature.
#[test]
fn a_bohr_trajectory_is_refused_by_the_unit_check() {
    let db = TestDb::new("irc-unit");
    let dir = irc_job(&db, "hcoh", "p1c-h2co-irc");
    let path = dir.join("input_IRC_F_trj.xyz");
    let text = std::fs::read_to_string(&path).unwrap();
    let scaled: Vec<String> = text
        .lines()
        .map(|l| match l.split_whitespace().collect::<Vec<_>>().as_slice() {
            [e, x, y, z] if x.parse::<f64>().is_ok() => {
                let s = |v: &str| v.parse::<f64>().unwrap() / crate::parse::units::Angstrom::BOHR_TO_ANGSTROM;
                format!("{e} {:.8} {:.8} {:.8}", s(x), s(y), s(z))
            }
            _ => l.to_string(),
        })
        .collect();
    std::fs::write(&path, scaled.join("\n")).unwrap();
    match problem(&db, "job:hcoh/irc:F") {
        p @ SourceProblem::IrcUnitCheck { end: IrcDirection::F, ratio: Some(_) } => {
            let SourceProblem::IrcUnitCheck { ratio: Some(r), .. } = &p else { unreachable!() };
            assert!(r.starts_with("1.88"), "{r}");
            let m = RefusedReason::Source(p.clone()).message();
            assert!(m.contains(r.as_str()) && m.contains("Bohr↔Å"), "{m}");
        }
        other => panic!("expected IrcUnitCheck, got {other:?}"),
    }
}

// ───────────────────────────── E6: the mode base ─────────────────────────────

/// A Connectivity child of an `OptTS Freq IRC` job — `job:<id>/mode:6:±0.5` — stays Recorded: the
/// mode base is the job's TS through `job_ts_geometry`, not the bare `job:` that E3 refuses.
/// NEGATIVE CONTROL (`ctl:e6`): route the base in `lineage::mode_displaced` through
/// `SourceRef::Job` (`resolve_stored`) → `IrcNeedsFrame` → Unrecorded → red.
#[test]
fn a_mode_child_of_an_optts_freq_irc_job_stays_recorded() {
    use crate::lineage::tests::{input_of, saddle_job, ts_side_frame};
    let db = TestDb::new("irc-e6");
    let (base, f) = saddle_job(&db, "ts", "! r2SCAN-3c OptTS Freq IRC\n");
    for (claim, phase) in [("job:ts/mode:6:+0.5", 0.25), ("job:ts/mode:6:-0.5", 0.75)] {
        let child = input_of("! r2SCAN-3c Opt\n", &ts_side_frame(&base, &f, 6, 0.5, phase));
        let stamp = stamp_for(&db.conn, &LineageRef::parse_canonical(claim).unwrap(), &child).unwrap();
        assert_eq!(stamp, SourceStamp::Recorded { source_ref: claim.into(), source_job_id: Some("ts".into()) }, "[ctl:e6] {claim}");
    }
    // The job itself is an IRC job: its bare `job:` is refused.
    assert_eq!(problem(&db, "job:ts"), SourceProblem::IrcNeedsFrame { id: "ts".into() });
}

// ───────────────────────────── G1 Part B: E8, E9, E10, the reader's refusals ─────────────────────────────

/// E8: an IRC job whose input holds a second job (`$new_job`) names none of its geometries — every
/// `irc:` form and the bare `job:` are R4 `IrcMultiStep`, with the line — because which step the
/// stored TS and trajectories belong to is unmeasured. A `$new_job` inside a `#` comment is not a
/// second job. NEGATIVE CONTROL (`ctl:multistep`): drop the `second_job_line` arm in
/// `resolve_db_conn` → `irc:F` is served (and the bare `job:` is `IrcNeedsFrame`) → red.
#[test]
fn a_multi_step_irc_job_names_no_geometry() {
    let db = TestDb::new("irc-multistep");
    irc_job(&db, "multi", "p1c-h2co-irc");
    let one_job = input_of_case("p1c-h2co-irc");
    let lines = one_job.lines().count();
    let multi = format!("{one_job}\n$new_job\n! XTB Opt\n* xyz 0 1\nH 0 0 0\nH 0 0 0.74\n*\n");
    db.conn.execute("UPDATE jobs SET input_content = ?1 WHERE id = 'multi'", [&multi]).unwrap();
    let want = SourceProblem::IrcMultiStep { line: lines + 2 };
    for reference in ["job:multi/irc:F", "job:multi/irc:B", "job:multi/irc:TS", "job:multi"] {
        assert_eq!(problem(&db, reference), want, "[ctl:multistep] {reference}");
    }
    let m = RefusedReason::Source(want).message();
    assert!(m.contains("second job") && m.contains(&format!("line {}", lines + 2)), "{m}");
    let err = super::tools::geometry::get_geometry(&db.conn, "job:multi/irc:F").expect_err("[ctl:multistep] get_geometry");
    assert!(err.to_string().contains("second job"), "{err}");
    // Commented out, it is one job again.
    let commented = format!("{one_job}\n# $new_job\n");
    db.conn.execute("UPDATE jobs SET input_content = ?1 WHERE id = 'multi'", [&commented]).unwrap();
    assert!(resolve(&db, "job:multi/irc:F").is_ok());
    assert_eq!(problem(&db, "job:multi"), SourceProblem::IrcNeedsFrame { id: "multi".into() });
}

/// E9: the ends of a `! OptTS IRC` whose OptTS did not converge (its stored `converged` is
/// `Some(false)`; a synthetic results row, the stored data only — `output.out` is not read) are R4
/// `NotConverged`, as `irc:TS` is in the classifier. NEGATIVE CONTROL (`ctl:optts_fail`): drop the
/// `converged == Some(false)` check in `resolve::irc_end_geometry` → the F end is served → red.
#[test]
fn the_ends_of_a_non_converged_optts_are_refused() {
    let db = TestDb::new("irc-optts-fail");
    irc_job(&db, "optts", "p1e-hcn-optts-irc");
    assert!(resolve(&db, "job:optts/irc:F").is_ok(), "converged: the end is a source");
    let stored: String = db.conn.query_row("SELECT data_json FROM results WHERE job_id = 'optts'", [], |r| r.get(0)).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&stored).unwrap();
    v["converged"] = serde_json::json!(false);
    db.conn.execute("UPDATE results SET data_json = ?1 WHERE job_id = 'optts'", [v.to_string()]).unwrap();
    for reference in ["job:optts/irc:F", "job:optts/irc:B"] {
        assert_eq!(problem(&db, reference), SourceProblem::NotConverged, "[ctl:optts_fail] {reference}");
    }
    let level = "! XTB\n";
    assert_eq!(
        classify("! XTB Opt\n", level, &resolve(&db, "job:optts/irc:F")),
        Disposition::Refused(vec![RefusedReason::Source(SourceProblem::NotConverged)]),
        "[ctl:optts_fail] even for an Opt"
    );
    // `irc:TS` resolves and the classifier refuses it, as before.
    let ts = resolve(&db, "job:optts/irc:TS");
    assert_eq!(ts.as_ref().unwrap().converged, Some(false));
    assert_eq!(classify("! XTB Opt\n", level, &ts), Disposition::Refused(vec![RefusedReason::Source(SourceProblem::NotConverged)]));
}

/// E10 through the resolver: a trajectory whose only frame is the TS is R4 `IrcEndIsTs`, the max
/// |Δd| held as text. (The reader's own control, `ctl:end_is_ts`, is in `parse::irc::tests`.)
#[test]
fn an_end_equal_to_the_ts_is_refused_through_the_resolver() {
    let db = TestDb::new("irc-end-is-ts");
    let dir = irc_job(&db, "hcoh", "p1c-h2co-irc");
    let g = read_job_results(&db.conn, "hcoh").unwrap().unwrap().final_geometry;
    let rows: Vec<String> = g.elements.iter().zip(&g.xyz_angstrom).map(|(e, x)| format!("{e} {:.10} {:.10} {:.10}", x[0], x[1], x[2])).collect();
    std::fs::write(dir.join("input_IRC_F_trj.xyz"), format!("{}\nthe TS\n{}\n", rows.len(), rows.join("\n"))).unwrap();
    match problem(&db, "job:hcoh/irc:F") {
        p @ SourceProblem::IrcEndIsTs { end: IrcDirection::F, .. } => {
            let m = RefusedReason::Source(p).message();
            assert!(m.contains("the IRC F end is the TS") && m.contains("not an endpoint"), "{m}");
        }
        other => panic!("expected IrcEndIsTs, got {other:?}"),
    }
}

/// F1 and F2 through the resolver: a trajectory cut by a blank line after frame 0, and one with a
/// `NaN` in its first frame, are refused with the reader's reason — never frame 0, never a panic
/// (the `NaN` would otherwise reach `mo::median`'s sort through `resolve_db_conn`).
#[test]
fn a_cut_or_non_finite_trajectory_is_refused_through_the_resolver() {
    let db = TestDb::new("irc-reader");
    let dir = irc_job(&db, "hcoh", "p1c-h2co-irc");
    let path = dir.join("input_IRC_F_trj.xyz");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.insert(6, "");
    std::fs::write(&path, lines.join("\n")).unwrap();
    let why = |reference: &str| match resolve(&db, reference) {
        Err(ResolveError::Other(why)) => why,
        other => panic!("{reference}: expected a reader failure, got {other:?}"),
    };
    assert!(why("job:hcoh/irc:F").contains("is not read to its end: line 8"), "{}", why("job:hcoh/irc:F"));
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    lines[2] = "  C       NaN     -0.128181      0.000068".into();
    std::fs::write(&path, lines.join("\n")).unwrap();
    assert!(why("job:hcoh/irc:F").contains("frame 0 of `input_IRC_F_trj.xyz` has a coordinate that is not a finite number"));
    let err = super::tools::geometry::get_geometry(&db.conn, "job:hcoh/irc:F").expect_err("get_geometry");
    assert!(err.to_string().contains("not a finite number"), "{err}");
}

// ───────────────────────────── G1 Part B: the verdict in the read tools ─────────────────────────────

/// `get_geometry`, `measure` and `compare_geometry` on an `irc:F|B` source carry the end's direction
/// and verdict (`irc_end`), in the result the client receives; on `irc:TS` and every other source the
/// field is absent. NEGATIVE CONTROL (`ctl:read_verdict`): leave `irc_end: None` in `get_geometry`'s
/// view → red.
#[test]
fn the_read_tools_report_an_irc_ends_direction_and_verdict() {
    use super::tools::compare::compare_geometry;
    use super::tools::geometry::{get_geometry, measure};
    let db = TestDb::new("irc-reads");
    irc_job(&db, "hcoh", "p1c-h2co-irc");
    let b = IrcEndStatus { end: IrcDirection::B, verdict: IrcEndVerdict::MaxIterations };
    let f = IrcEndStatus { end: IrcDirection::F, verdict: IrcEndVerdict::Converged };

    // From G1d the view also carries the end's detail (`the_read_tools_show_each_irc_ends_detail_beside_its_verdict`);
    // here only the direction and the verdict are compared.
    let status = |j: &serde_json::Value| serde_json::json!({ "end": j["end"], "verdict": j["verdict"] });
    let g = get_geometry(&db.conn, "job:hcoh/irc:B").unwrap();
    assert_eq!(g.irc_end.as_ref().map(|v| v.status), Some(b), "[ctl:read_verdict]");
    let json = serde_json::to_value(&g).unwrap();
    assert_eq!(status(&json["irc_end"]), serde_json::json!({ "end": "B", "verdict": "max_iterations" }), "[ctl:read_verdict] {json}");
    assert_eq!(g.source_kind, "irc_end");

    let m = serde_json::to_value(measure(&db.conn, "job:hcoh/irc:F", &[0, 1]).unwrap()).unwrap();
    assert_eq!(status(&m["irc_end"]), serde_json::json!({ "end": "F", "verdict": "converged" }), "{m}");

    let c = compare_geometry(&db.conn, "job:hcoh/irc:F", "job:hcoh/irc:TS", None).unwrap();
    assert_eq!((c.a_irc_end.as_ref().map(|v| v.status), c.b_irc_end.as_ref().map(|v| v.status)), (Some(f), None));
    let c = serde_json::to_value(&c).unwrap();
    assert_eq!(c["a_irc_end"]["verdict"], "converged", "{c}");
    assert!(c.get("b_irc_end").is_none(), "{c}");

    let ts = serde_json::to_value(get_geometry(&db.conn, "job:hcoh/irc:TS").unwrap()).unwrap();
    assert!(ts.get("irc_end").is_none(), "{ts}");
}

// ───────────────────────────── G1d Part B: the end's detail in the read tools ─────────────────────────────

/// The `irc_end` object of a read tool's JSON result, by key.
fn irc_end_json(v: &serde_json::Value, key: &str) -> serde_json::Map<String, serde_json::Value> {
    v[key].as_object().unwrap_or_else(|| panic!("no `{key}` object in {v}")).clone()
}

fn num(o: &serde_json::Map<String, serde_json::Value>, key: &str) -> f64 {
    o.get(key).and_then(serde_json::Value::as_f64).unwrap_or_else(|| panic!("no number `{key}` in {o:?}"))
}

/// The numeric detail keys, which an absent detail omits.
const DETAIL_KEYS: [&str; 5] = ["frames", "end_minus_ts_eh", "end_minus_ts_kcal_mol", "max_grad_eh_per_bohr", "rms_grad_eh_per_bohr"];

/// `get_geometry`, `measure` and `compare_geometry` show an IRC end's detail beside its verdict, in
/// the JSON the client receives (ADR-029 §2a): the r2SCAN-3c B end (MaxIter) 20 frames, −1.70
/// kcal/mol, max|G| 0.003272; its F end −8.61; the forward-only run's F end −1.38, 6 frames. The sign
/// is the end minus the TS: every end lies below its TS, so every value is negative. kcal/mol is
/// exactly `end_minus_ts_eh × HARTREE_TO_KCAL_MOL`, and within 1e-3 of ORCA's printed dE. Every
/// numeric key names its unit (rule #11). The forward-only run's B end is refused as not run, never
/// shown as a failed parse. NEGATIVE CONTROLS: `ctl:sign` — compute `E_TS − E_end` in
/// `path_summary::end_detail` → red; `ctl:kcal_factor` — convert with `ORCA_IRC_DE_FACTOR` in
/// `IrcEndView::of` → the exact equality is red.
#[test]
fn the_read_tools_show_each_irc_ends_detail_beside_its_verdict() {
    use super::tools::compare::compare_geometry;
    use super::tools::geometry::{get_geometry, measure};
    use super::tools::test_support::unitless_numeric_keys;
    use crate::parse::units::HARTREE_TO_KCAL_MOL;
    let db = TestDb::new("irc-detail-reads");
    irc_job(&db, "both", "dft-71eb295a");
    irc_job(&db, "fwd", "dft-a7ae475b");

    // Each end: (verdict, frames, the printed dE in kcal/mol, max|G|, RMS(G)) from its PATH SUMMARY row.
    let check = |o: &serde_json::Map<String, serde_json::Value>, label: &str, want: (&str, u64, f64, f64, f64)| {
        let (verdict, frames, printed_kcal, max, rms) = want;
        assert_eq!(o["verdict"], verdict, "{label}: the verdict beside the numbers");
        assert_eq!(o["frames"], frames, "{label}");
        let (eh, kcal) = (num(o, "end_minus_ts_eh"), num(o, "end_minus_ts_kcal_mol"));
        assert!(eh < 0.0 && kcal < 0.0, "[ctl:sign] {label}: the end lies below the TS, so end − TS < 0: {eh} Eh, {kcal} kcal/mol");
        assert!((kcal - printed_kcal).abs() < 1e-3, "[ctl:sign] {label}: {kcal} kcal/mol against ORCA's printed {printed_kcal}");
        assert_eq!(kcal, eh * HARTREE_TO_KCAL_MOL, "[ctl:kcal_factor] {label}: kcal/mol is converted with HARTREE_TO_KCAL_MOL, once");
        assert_eq!((num(o, "max_grad_eh_per_bohr"), num(o, "rms_grad_eh_per_bohr")), (max, rms), "{label}");
        assert!(!o.contains_key("detail_absent"), "{label}: {o:?}");
        assert_eq!(unitless_numeric_keys(&serde_json::Value::Object(o.clone()), &["frames"]), Vec::<String>::new(), "{label}");
    };

    let g = serde_json::to_value(get_geometry(&db.conn, "job:both/irc:B").unwrap()).unwrap();
    let b = irc_end_json(&g, "irc_end");
    assert_eq!(b["end"], "B");
    check(&b, "71eb B", ("max_iterations", 20, -1.703300, 0.003272, 0.000549));
    assert!((num(&b, "end_minus_ts_eh") - (-1048.824085 - -1048.821370)).abs() < 1e-9);

    let m = serde_json::to_value(measure(&db.conn, "job:both/irc:F", &[0, 1]).unwrap()).unwrap();
    check(&irc_end_json(&m, "irc_end"), "71eb F", ("converged", 19, -8.614264, 0.001265, 0.000498));

    let c = serde_json::to_value(compare_geometry(&db.conn, "job:fwd/irc:F", "job:fwd/irc:TS", None).unwrap()).unwrap();
    check(&irc_end_json(&c, "a_irc_end"), "a7ae F", ("converged", 6, -1.377478, 0.001560, 0.000473));
    assert!(c.get("b_irc_end").is_none(), "irc:TS has no irc_end: {c}");
    let c = serde_json::to_value(compare_geometry(&db.conn, "job:both/irc:F", "job:both/irc:B", None).unwrap()).unwrap();
    assert_eq!((irc_end_json(&c, "a_irc_end")["frames"].clone(), irc_end_json(&c, "b_irc_end")["frames"].clone()), (serde_json::json!(19), serde_json::json!(20)));

    // The forward-only run's B end did not run: the source is refused as not run, and no read path
    // calls that a parse failure (its stored warning is never shown as a detail_absent).
    for refused in [
        get_geometry(&db.conn, "job:fwd/irc:B").map(|_| ()),
        measure(&db.conn, "job:fwd/irc:B", &[0, 1]).map(|_| ()),
        compare_geometry(&db.conn, "job:fwd/irc:F", "job:fwd/irc:B", None).map(|_| ()),
    ] {
        let text = refused.expect_err("a direction that did not run is not a source").to_string();
        assert!(text.contains("the IRC job ran no B direction"), "{text}");
        assert!(!text.contains("not read") && !text.contains("parse") && !text.contains("detail"), "{text}");
    }
}

/// An absent detail is omitted, never zeroed or guessed, and `detail_absent` says why: a row parsed
/// before v9 asks for a re-parse; a v9 row quotes the parse warning for that end — the end's own
/// check (the other end still shown) or the block-level one (both ends). The pure core: a direction
/// that did not run says so (not a parse failure); a v9 row with no warning says that no warning
/// names why; a long warning is cut to `DETAIL_ABSENT_MAX_BYTES`. NEGATIVE CONTROL
/// (`ctl:absent_reason`): leave `detail_absent` out of the result (`#[serde(skip_serializing)]` on
/// it) → red.
#[test]
fn an_absent_irc_end_detail_is_omitted_with_its_reason() {
    use super::tools::compare::compare_geometry;
    use super::tools::geometry::{get_geometry, IrcEndDetailView, IrcEndView, DETAIL_ABSENT_MAX_BYTES};
    use crate::parse::irc::path_summary::{end_warning_prefix, BLOCK_WARNING_PREFIX};
    let db = TestDb::new("irc-detail-absent");
    let input = input_of_case("dft-71eb295a");
    let shown_keys = |o: &serde_json::Map<String, serde_json::Value>| DETAIL_KEYS.iter().filter(|k| o.contains_key(**k)).copied().collect::<Vec<_>>();
    let absent = |reference: &str| {
        let v = serde_json::to_value(get_geometry(&db.conn, reference).unwrap()).unwrap();
        let o = irc_end_json(&v, "irc_end");
        assert_eq!(shown_keys(&o), Vec::<&str>::new(), "{reference}: an absent detail is omitted: {o:?}");
        assert!(o.contains_key("verdict"), "{reference}: the verdict stays: {o:?}");
        o.get("detail_absent").and_then(|r| r.as_str()).map(str::to_string).unwrap_or_else(|| panic!("[ctl:absent_reason] {reference}: no reason: {o:?}"))
    };

    // Parsed before v9: the stored row as a v8 parse wrote it (verdicts, no details, no IRC warning).
    irc_job(&db, "old", "dft-71eb295a");
    let json: String = db.conn.query_row("SELECT data_json FROM results WHERE job_id = 'old'", [], |r| r.get(0)).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["parser_version"] = serde_json::json!(8);
    let irc = v["irc"].as_object_mut().unwrap();
    irc.remove("forward_detail");
    irc.remove("backward_detail");
    db.conn.execute("UPDATE results SET data_json = ?1, parser_version = 8 WHERE job_id = 'old'", [v.to_string()]).unwrap();
    for end in ["F", "B"] {
        assert_eq!(absent(&format!("job:old/irc:{end}")), "the end's detail is not stored (parser v8): parsed before v9 — re-parse this job", "[ctl:absent_reason]");
    }

    // A failed per-end check: the B end row's printed dE off by 6e-3 kcal/mol, re-parsed. B quotes its
    // own warning; F is still shown.
    let dir = irc_job(&db, "bad", "dft-71eb295a");
    let out = std::fs::read_to_string(dir.join("output.out")).unwrap();
    let block = out.find("IRC PATH SUMMARY").unwrap();
    let edited = format!("{}{}", &out[..block], out[block..].replacen("-1048.824085   -1.703300", "-1048.824085   -1.709300", 1));
    assert_ne!(edited, out);
    std::fs::write(dir.join("output.out"), edited).unwrap();
    assert!(matches!(parse_and_store(&db.conn, "bad", dir.to_str().unwrap(), &input), ParseOutcome::Parsed));
    let why = absent("job:bad/irc:B");
    assert!(why.starts_with(&end_warning_prefix(IrcDirection::B)) && why.contains("dE -1.709300 kcal/mol") && why.contains("over the 1e-3 budget"), "[ctl:absent_reason] {why}");
    let f = serde_json::to_value(get_geometry(&db.conn, "job:bad/irc:F").unwrap()).unwrap();
    assert_eq!(irc_end_json(&f, "irc_end")["frames"], 19, "the F end is not blamed for B's check: {f}");

    // A failed block-level check: the `Eh/Bohr` line gone, re-parsed. Both ends quote it.
    let dir = irc_job(&db, "noeh", "dft-71eb295a");
    let out = std::fs::read_to_string(dir.join("output.out")).unwrap();
    std::fs::write(dir.join("output.out"), out.replacen("All gradients are in Eh/Bohr.\n", "", 1)).unwrap();
    assert!(matches!(parse_and_store(&db.conn, "noeh", dir.to_str().unwrap(), &input), ParseOutcome::Parsed));
    let block_why = format!("{BLOCK_WARNING_PREFIX}the line `All gradients are in Eh/Bohr.` is missing, so the gradient unit is not the file's");
    assert_eq!((absent("job:noeh/irc:F"), absent("job:noeh/irc:B")), (block_why.clone(), block_why), "[ctl:absent_reason]");
    let c = serde_json::to_value(compare_geometry(&db.conn, "job:noeh/irc:F", "job:noeh/irc:B", None).unwrap()).unwrap();
    for side in ["a_irc_end", "b_irc_end"] {
        let o = irc_end_json(&c, side);
        assert!(o.contains_key("detail_absent") && shown_keys(&o).is_empty(), "[ctl:absent_reason] {side}: {o:?}");
    }

    // The pure core on the stored v9 row of a run where both details were read.
    let stored = read_job_results(&db.conn, "old").unwrap().unwrap();
    let mut v9 = read_job_results(&db.conn, "noeh").unwrap().unwrap();
    assert_eq!(stored.parser_version, 8);
    let reason = |view: IrcEndView| match view.detail {
        IrcEndDetailView::Absent { detail_absent } => detail_absent,
        shown => panic!("expected an absent detail, got {shown:?}"),
    };
    let not_run = IrcEndStatus { end: IrcDirection::B, verdict: IrcEndVerdict::Absent };
    let why = reason(IrcEndView::of(not_run, &v9));
    assert_eq!(why, "the IRC B direction did not run");
    v9.parse_warnings.clear();
    let f = IrcEndStatus { end: IrcDirection::F, verdict: IrcEndVerdict::Converged };
    assert_eq!(reason(IrcEndView::of(f, &v9)), "the end's detail is not stored, and no parse warning of parser v9 names why");
    v9.parse_warnings = vec![format!("{}{}", end_warning_prefix(IrcDirection::F), "x".repeat(2_000))];
    let long = reason(IrcEndView::of(f, &v9));
    assert!(long.len() <= DETAIL_ABSENT_MAX_BYTES && long.ends_with('…') && long.starts_with(&end_warning_prefix(IrcDirection::F)), "{} bytes", long.len());
}
