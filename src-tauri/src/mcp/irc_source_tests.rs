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
    irc_job(&db, "hcoh", "p1c-h2co-irc");
    irc_job(&db, "fwd", "dft-a7ae475b");
    irc_job(&db, "both", "dft-71eb295a");
    irc_job(&db, "optts", "p1e-hcn-optts-irc");
    assert_eq!(PARSER_VERSION, 8);
    assert_eq!(stored("hcoh").parser_version, 8);
    assert_eq!(stored("hcoh").irc, Some(IrcSummary { forward: Converged, backward: MaxIterations }));
    assert_eq!(stored("fwd").irc, Some(IrcSummary { forward: Converged, backward: Absent }));
    assert_eq!(stored("both").irc, Some(IrcSummary { forward: Converged, backward: MaxIterations }));
    assert_eq!(stored("optts").irc, Some(IrcSummary { forward: Converged, backward: Converged }));
    assert_eq!(stored("optts").converged, Some(true), "the OptTS of `! OptTS IRC` converged");
    assert_eq!(stored("hcoh").converged, None, "a plain IRC has no optimization verdict");

    // No heading at all: Absent / Absent, still Some.
    let dir = parsed_job(&db.conn, &db.dir, "silent", "p1c-h2co-irc", &input_of_case("p1c-h2co-irc"));
    std::fs::write(dir.join("output.out"), "no IRC heading here\n").unwrap();
    assert!(matches!(parse_and_store(&db.conn, "silent", dir.to_str().unwrap(), &input_of_case("p1c-h2co-irc")), ParseOutcome::Parsed));
    assert_eq!(stored("silent").irc, Some(IrcSummary { forward: Absent, backward: Absent }));

    // The same files under a non-IRC input: no verdict stored.
    parsed_job(&db.conn, &db.dir, "plain", "p1c-h2co-irc", &inline_input("p1c-h2co-irc", "! XTB\n"));
    assert_eq!(stored("plain").irc, None);

    // An IRC job whose output.out is gone: the verdict could not be read, so it is None.
    let dir = parsed_job(&db.conn, &db.dir, "noout", "p1c-h2co-irc", &input_of_case("p1c-h2co-irc"));
    std::fs::remove_file(dir.join("output.out")).unwrap();
    assert!(matches!(parse_and_store(&db.conn, "noout", dir.to_str().unwrap(), &input_of_case("p1c-h2co-irc")), ParseOutcome::Parsed));
    assert_eq!(stored("noout").irc, None);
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

    let g = get_geometry(&db.conn, "job:hcoh/irc:B").unwrap();
    assert_eq!(g.irc_end, Some(b), "[ctl:read_verdict]");
    let json = serde_json::to_value(&g).unwrap();
    assert_eq!(json["irc_end"], serde_json::json!({ "end": "B", "verdict": "max_iterations" }), "[ctl:read_verdict] {json}");
    assert_eq!(g.source_kind, "irc_end");

    let m = serde_json::to_value(measure(&db.conn, "job:hcoh/irc:F", &[0, 1]).unwrap()).unwrap();
    assert_eq!(m["irc_end"], serde_json::json!({ "end": "F", "verdict": "converged" }), "{m}");

    let c = compare_geometry(&db.conn, "job:hcoh/irc:F", "job:hcoh/irc:TS", None).unwrap();
    assert_eq!((c.a_irc_end, c.b_irc_end), (Some(f), None));
    let c = serde_json::to_value(&c).unwrap();
    assert_eq!(c["a_irc_end"]["verdict"], "converged", "{c}");
    assert!(c.get("b_irc_end").is_none(), "{c}");

    let ts = serde_json::to_value(get_geometry(&db.conn, "job:hcoh/irc:TS").unwrap()).unwrap();
    assert!(ts.get("irc_end").is_none(), "{ts}");
}
