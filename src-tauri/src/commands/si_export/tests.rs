//! Tests for the SI export's pure core (`commands::si_export`): the keyword predicates and the
//! qualification, folder order and units, the directory names, and the text of `INDEX.csv`, the xyz,
//! `JOB_INFO.txt` and `README.txt`. Each invariant's named assertion goes red under the control listed
//! on its test. The whole export, its post-conditions and their controls are in
//! `commands/si_export_run/tests.rs`.

use crate::commands::reparse::StaleReason;
use crate::commands::si_codes::SiCode;
use crate::commands::si_export::classify::*;
use crate::commands::si_export::layout::*;
use crate::commands::si_export::plan::{JobFacts, Placement};
use crate::commands::si_export::text::*;
use crate::csv::{parse_records, strip_bom};
use crate::results::FinalGeometry;

fn view(converged: Option<bool>, atoms: usize) -> StoredView {
    let json = serde_json::json!({
        "converged": converged,
        "final_geometry": { "elements": vec!["C"; atoms], "xyz_angstrom": vec![[0.0, 0.0, 0.0]; atoms] },
    });
    StoredView::parse(&json.to_string()).unwrap()
}

fn code(text: &str) -> SiCode {
    SiCode::parse_canonical(text).unwrap()
}

// --- classify ------------------------------------------------------------------------------------

/// Item 6: the stored verdict qualifies a `! Opt`, a `! COpt` and a `NormalOpt` job — no Opt keyword
/// list decides — and each exclusion holds on its own. NEGATIVE CONTROLS (each removes one clause of
/// `qualifies` → red at its tag): `[ctl:q_status]`, `[ctl:q_converged]`, `[ctl:q_geometry]`,
/// `[ctl:q_irc]`, `[ctl:q_md]`, `[ctl:q_scan]`, `[ctl:q_neb]`, `[ctl:q_goat]`.
#[test]
fn qualification_is_the_stored_verdict_and_each_exclusion_holds() {
    let ok = view(Some(true), 3);
    for input in ["! r2SCAN-3c Opt\n* xyz 0 1\n*\n", "! XTB COpt\n", "! B3LYP D3BJ def2-SVP Opt NormalOpt Freq\n", "! r2SCAN-3c OptTS\n"] {
        assert!(qualifies("parsed", input, Some(&ok)), "{input:?} qualifies");
    }
    assert!(!qualifies("completed", "! Opt", Some(&ok)), "[ctl:q_status] a completed (unparsed) job");
    assert!(!qualifies("parsed", "! Opt", Some(&view(Some(false), 3))), "[ctl:q_converged] not converged");
    assert!(!qualifies("parsed", "! Opt", Some(&view(None, 3))), "[ctl:q_converged] no verdict (SP, scan, NEB)");
    assert!(!qualifies("parsed", "! Opt", Some(&view(Some(true), 0))), "[ctl:q_geometry] an empty geometry");
    assert!(!qualifies("parsed", "! Opt", None), "no results row");
    assert!(!qualifies("parsed", "! r2SCAN-3c IRC\n", Some(&ok)), "[ctl:q_irc] ! IRC");
    assert!(!qualifies("parsed", "! r2SCAN-3c Opt\n%IRC MaxIter 20 end\n", Some(&ok)), "[ctl:q_irc] %irc");
    assert!(!qualifies("parsed", "! XTB MD\n", Some(&ok)), "[ctl:q_md] ! MD");
    assert!(!qualifies("parsed", "! XTB\n%md\n run 100\nend\n", Some(&ok)), "[ctl:q_md] %md");
    assert!(!qualifies("parsed", "! Opt\n%geom Scan\n B 0 1 = 1.4, 2.4, 6\nend\nend\n", Some(&ok)), "[ctl:q_scan] a scan");
    assert!(!qualifies("parsed", "! XTB NEB-TS\n", Some(&ok)), "[ctl:q_neb] a NEB");
    assert!(!qualifies("parsed", "! XTB GOAT\n", Some(&ok)), "[ctl:q_goat] GOAT");
}

/// Whole tokens only: `%mdci` and `! DLPNO-CCSD(T)` are not MD, `IRCx` is not IRC.
#[test]
fn irc_and_md_are_whole_tokens() {
    assert!(!is_md("! DLPNO-CCSD(T) cc-pVTZ\n%mdci TCutPNO 1e-7 end\n"));
    assert!(!is_irc("! Opt IRCx\n"));
    assert!(is_irc("! irc\n") && is_md("! md\n"), "case-insensitive");
    assert!(!is_md("! Opt\n# %md would go here\n"), "a commented block is not one");
}

/// Item 6 (M5): `ts` iff a `!` line has the whole token `OptTS` (any case), else `min`; nothing for a
/// job that does not qualify. NEGATIVE CONTROL: test `OptTS` as a substring → `OptTSx` reads `ts` →
/// red at `[ctl:kind_token]`.
#[test]
fn kind_is_the_requested_search_by_whole_token() {
    assert_eq!(kind_of(true, "! r2SCAN-3c OptTS Freq\n"), Some(Kind::Ts));
    assert_eq!(kind_of(true, "! r2scan-3c opTts\n"), Some(Kind::Ts), "case-insensitive");
    assert_eq!(kind_of(true, "! XTB COpt\n"), Some(Kind::Min), "a COpt job is min, not empty");
    assert_eq!(kind_of(true, "! Opt OptTSx\n"), Some(Kind::Min), "[ctl:kind_token] OptTSx is not OptTS");
    assert_eq!(kind_of(true, "! Opt\n%geom\n Calc_Hess true\nend # OptTS\n"), Some(Kind::Min), "OptTS off a ! line");
    assert_eq!(kind_of(false, "! OptTS\n"), None);
}

/// Item 5: `constrained` iff a `%geom` block holds a `Constraints` token — single-line, multi-line,
/// any case — and not a `Constraints` word elsewhere. NEGATIVE CONTROL: treat every `%` block as
/// `%geom` → red at `[ctl:constrained]`.
#[test]
fn constrained_is_a_constraints_block_in_geom() {
    assert!(has_geom_constraints("! Opt\n%geom Constraints {B 0 1 C} end end\n* xyz 0 1\n*\n"));
    assert!(has_geom_constraints("! Opt\n%Geom\n  MaxIter 50\n  constraints\n    {C 0 C}\n  end\nend\n"));
    assert!(has_geom_constraints("! Opt\n%pal nprocs 4 end %geom Constraints {A 0 1 2 C} end end\n"));
    assert!(!has_geom_constraints("! Opt\n%geom MaxIter 50 end\n"));
    assert!(!has_geom_constraints("! Opt\n%geom MaxIter 50 end\n%scf\n Constraints 1\nend\n"), "[ctl:constrained] another block");
    assert!(!has_geom_constraints("! Opt\n%geom MaxIter 50 # Constraints later\nend\n"), "a comment");
    assert!(!has_geom_constraints("! Opt Constraints\n%geom maxiter 5 end\n"), "a ! line");
    assert!(!has_geom_constraints("! Opt\n%geom MaxIter 5 end\n* xyz 0 1\nConstraints 0 0 0\n*\n"), "the coordinates end the region");
}

/// Item 5: `method` is every `!` line, `!` stripped, trimmed, joined by one space.
#[test]
fn method_joins_every_bang_line() {
    assert_eq!(method_of("! r2SCAN-3c  Opt\n%pal nprocs 4 end\n  !  Freq TightSCF \n* xyz 0 1\n*\n"), "r2SCAN-3c  Opt Freq TightSCF");
    assert_eq!(method_of("%geom end\n"), "");
}

/// A stored row written before a field existed reads that field as absent, never a guess; a row
/// that is not JSON is an error.
#[test]
fn the_stored_view_reads_old_rows_and_refuses_garbage() {
    let old = StoredView::parse(r#"{"parser_version": 3, "final_energy_eh": -1.0}"#).unwrap();
    assert_eq!((old.converged, old.final_geometry.is_none(), old.temperature_k()), (None, true, None));
    let thermo = StoredView::parse(r#"{"thermochemistry": {"temperature_k": 298.15, "el_energy_eh": 0}}"#).unwrap();
    assert_eq!(thermo.temperature_k(), Some(298.15));
    assert!(StoredView::parse("not json").is_err());
}

// --- layout --------------------------------------------------------------------------------------

fn group(id: &str, name: &str, parent: Option<&str>, created_at: &str) -> SiGroup {
    SiGroup { id: id.into(), name: name.into(), parent_id: parent.map(Into::into), created_at: created_at.into() }
}

fn ojob(id: &str, group_id: &str, created_at: &str) -> OrderedJob {
    OrderedJob { id: id.into(), group_id: group_id.into(), created_at: created_at.into(), status: "parsed".into() }
}

/// Terms: pre-order; a group's own jobs (by `created_at`, then id) before its sub-groups (by name in
/// code-point order — `Z` < `a` < `É` — then `created_at`, then id). NEGATIVE CONTROL: sort sub-groups
/// by `created_at` only → red at `[ctl:folder_order]`.
#[test]
fn folder_order_is_own_jobs_then_sub_groups_by_code_point_name() {
    let groups = [
        group("r", "Root", None, "t0"),
        group("ga", "a", Some("r"), "t1"),
        group("gZ", "Z", Some("r"), "t5"),
        group("gE", "Éster", Some("r"), "t0"),
        group("ga2", "a", Some("r"), "t0"),
        group("gsub", "sub", Some("ga"), "t2"),
    ];
    let jobs = [ojob("j3", "r", "t3"), ojob("j1", "r", "t1"), ojob("j2b", "r", "t2"), ojob("j2a", "r", "t2"), ojob("ja", "ga", "t1"), ojob("js", "gsub", "t1"), ojob("jZ", "gZ", "t1")];
    let tree = folder_tree("r", &groups, &jobs).unwrap();
    let folders: Vec<&str> = tree.folders.iter().map(|f| f.group_id.as_str()).collect();
    assert_eq!(folders, ["r", "gZ", "ga2", "ga", "gsub", "gE"], "[ctl:folder_order]");
    let order: Vec<&str> = tree.jobs_in_order().iter().map(|(j, _)| jobs[*j].id.as_str()).collect();
    assert_eq!(order, ["j1", "j2a", "j2b", "j3", "jZ", "ja", "js"]);
    assert_eq!(tree.folders[4].path_names, ["Root", "a", "sub"]);
    assert_eq!(tree.folders[4].rel_dir, "a-2/sub", "a sub-group's directory sits under its parent's");
    assert_eq!(tree.folders[2].rel_dir, "a", "the earlier of two `a` siblings keeps the name");
    assert_eq!(tree.folders[3].rel_dir, "a-2");
    assert_eq!(tree.folders[5].rel_dir, "ster", "slugified (a Latin `É` is not in item 4's tables)");
    assert!(folder_tree("nope", &groups, &jobs).is_none());
}

/// Terms: the root unit holds the root's **direct** jobs only; each direct sub-group's unit holds its
/// whole subtree, in folder order. NEGATIVE CONTROL: put every folder in the root's unit → red at
/// `[ctl:root_unit_direct]`.
#[test]
fn the_root_unit_holds_only_its_direct_jobs() {
    let groups = [group("r", "Root", None, "t0"), group("g1", "E1", Some("r"), "t1"), group("g1s", "deep", Some("g1"), "t1"), group("g2", "E2", Some("r"), "t2")];
    let jobs = [ojob("jr", "r", "t1"), ojob("j1", "g1", "t1"), ojob("j1s", "g1s", "t1"), ojob("j2", "g2", "t1")];
    let units = folder_tree("r", &groups, &jobs).unwrap().units(&jobs);
    let shape: Vec<(&str, Vec<&str>)> = units.iter().map(|u| (u.unit_id.as_str(), u.jobs.iter().map(|j| j.job_id.as_str()).collect())).collect();
    assert_eq!(shape, [("r", vec!["jr"]), ("g1", vec!["j1", "j1s"]), ("g2", vec!["j2"])], "[ctl:root_unit_direct]");
}

/// A corrupt cycle through the root terminates and visits each group once.
#[test]
fn a_cycle_in_the_tree_terminates() {
    let groups = [group("r", "Root", Some("d"), "t0"), group("d", "d", Some("r"), "t0"), group("e", "e", Some("d"), "t0")];
    let tree = folder_tree("r", &groups, &[]).unwrap();
    let ids: Vec<&str> = tree.folders.iter().map(|f| f.group_id.as_str()).collect();
    assert_eq!(ids, ["r", "d", "e"], "the root is not visited again below d");
}

/// Item 3: a slug is cut to 60 bytes at the last `-` within the first 61 bytes, else hard at 60.
/// NEGATIVE CONTROL: look for the `-` within the first 60 bytes only → red at `[ctl:cut60]`.
#[test]
fn a_slug_is_cut_to_sixty_bytes_at_a_separator() {
    let short = "a".repeat(60);
    assert_eq!(cut_slug(&short), short, "60 bytes stay");
    let at_55 = format!("{}-{}", "a".repeat(55), "b".repeat(20));
    assert_eq!(cut_slug(&at_55), "a".repeat(55));
    let at_60 = format!("{}-{}-{}", "a".repeat(50), "b".repeat(9), "c".repeat(20));
    assert_eq!(cut_slug(&at_60), format!("{}-{}", "a".repeat(50), "b".repeat(9)), "[ctl:cut60] a `-` as the 61st byte cuts at 60");
    let none = "c".repeat(75);
    assert_eq!(cut_slug(&none), "c".repeat(60), "no `-`: hard at 60");
    for s in [at_55, at_60, none] {
        let cut = cut_slug(&s);
        assert!(cut.len() <= SLUG_MAX && !cut.is_empty() && !cut.ends_with('-'));
    }
}

/// Item 3: a collision takes the smallest `N ≥ 2` that is neither a sibling's slug nor already given.
/// NEGATIVE CONTROL: ignore the siblings' own slugs → `a-2` given twice → red at `[ctl:collision_n]`.
#[test]
fn sibling_collisions_take_the_smallest_free_suffix() {
    let names = |s: &[&str]| sibling_dir_names(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>());
    assert_eq!(names(&["a", "a", "a-2"]), ["a", "a-3", "a-2"], "[ctl:collision_n]");
    assert_eq!(names(&["x", "x", "x"]), ["x", "x-2", "x-3"]);
    assert_eq!(names(&["b", "c"]), ["b", "c"]);
}

/// Item 3 / item 6: the job directory and the xyz file name.
#[test]
fn job_and_geometry_names() {
    let id = "02586c8f-1111-4000-8000-000000000001";
    assert_eq!(job_dir_name(&code("E2-034"), "Естер opt / TS", id), "E2-034_ester-opt-ts_02586c8f");
    assert_eq!(xyz_file_name(&code("E2-034"), "Естер opt / TS", id), format!("E2-034_ester-opt-ts_{id}.xyz"));
    assert!(is_path_safe_id(id) && !is_path_safe_id("../x") && !is_path_safe_id(""));
}

// --- text ----------------------------------------------------------------------------------------

fn facts(title: &str, e_eh: Option<f64>) -> JobFacts {
    JobFacts {
        job: 0,
        code: Some(code("E1-007")),
        job_id: "00000000-0000-4000-8000-000000000007".into(),
        title: title.into(),
        group_path: vec!["Sultones".into(), "E1, мінімуми".into()],
        status: "parsed".into(),
        method: "r2SCAN-3c Opt Freq".into(),
        e_eh,
        g_eh: Some(-1234.5),
        h_eh: None,
        zpe_eh: Some(0.1),
        t_k: Some(298.15),
        n_imag: Some(0),
        converged: Some(true),
        constrained: false,
        kind: Some(Kind::Min),
        created_utc: "2026-12-01 10:00:00".into(),
        completed_utc: None,
        placement: Placement::Dir("e1/E1-007_x_00000000".into()),
        geometry: Some((FinalGeometry { elements: vec!["O".into(), "H".into()], xyz_angstrom: vec![[0.0, -0.000000004, 1.25], [1e-9, 2.0, -3.5]] }, "x.xyz".into())),
    }
}

/// Item 5: only `title`, `group`, `method` are guarded, and a leading `= + - @ '` gets one `'`; a
/// negative `E_Eh` is untouched. NEGATIVE CONTROL: drop `=` from the guard → red at
/// `[ctl:formula_guard]`.
#[test]
fn the_formula_guard_touches_free_text_only() {
    assert_eq!(formula_guard("=1+1"), "'=1+1", "[ctl:formula_guard]");
    for (raw, guarded) in [("+x", "'+x"), ("-x", "'-x"), ("@x", "'@x"), ("'x", "''x"), ("E1 opt", "E1 opt"), ("", "")] {
        assert_eq!(formula_guard(raw), guarded);
    }
    let text = index_csv(&[row_values(&facts("=1+1", Some(-1234.56789012345)), Some(3))]);
    let rows = parse_records(strip_bom(&text)).unwrap();
    assert_eq!(rows[1].fields[2], "'=1+1", "[ctl:formula_guard] the title is guarded in the file");
    assert_eq!(rows[1].fields[6], "-1234.56789012345", "E_Eh is a number, never guarded");
}

/// Item 5: a BOM, the exact header, RFC 4180 quoting (`,` `"` CR LF), CRLF after every record, numbers
/// in shortest round-trip form, NULL → empty; and the reader gets every field back.
#[test]
fn index_csv_is_bom_rfc4180_crlf() {
    let row = row_values(&facts("a \"b\", c\nd", Some(-0.1 - 0.2)), Some(3));
    let text = index_csv(&[row.clone()]);
    assert!(text.starts_with(BOM));
    assert_eq!(crate::csv::records_end_in_crlf(strip_bom(&text)), Ok(()));
    let rows = parse_records(strip_bom(&text)).unwrap();
    assert_eq!(rows[0].fields, INDEX_COLUMNS);
    assert_eq!(rows[1].fields, row, "every field reads back as written");
    assert_eq!(row[6], "-0.30000000000000004", "shortest round-trip, not rounded");
    assert_eq!((row[8].as_str(), row[16].as_str()), ("", ""), "NULL is empty, never 0");
    assert_eq!(row[3], "Sultones / E1, мінімуми");
    assert_eq!((row[12].as_str(), row[13].as_str(), row[14].as_str(), row[18].as_str()), ("true", "false", "min", "3"));
}

/// Item 6: the xyz — atom count, line 2 exactly, `{:.8}` coordinates of the stored geometry.
#[test]
fn the_xyz_is_the_stored_geometry_with_line_2() {
    let text = xyz_text(&facts("t", None)).unwrap();
    assert_eq!(
        text,
        "2\nE1-007 job:00000000-0000-4000-8000-000000000007 (Å) kind=min constrained=false E_Eh=NA G_Eh=-1234.5 n_imag=0\n\
         O 0.00000000 -0.00000000 1.25000000\nH 0.00000000 2.00000000 -3.50000000\n"
    );
    let mut no_geometry = facts("t", None);
    no_geometry.geometry = None;
    assert_eq!(xyz_text(&no_geometry), None);
}

/// Item 8: `JOB_INFO.txt` is `key: value` per column, the line breaks of a value escaped reversibly.
#[test]
fn job_info_is_key_value_lines_and_reversible() {
    let values = row_values(&facts("line\none \\ two", Some(-1.5)), Some(2));
    let text = job_info(&values);
    assert!(text.starts_with("code: E1-007\njob_id: 00000000-0000-4000-8000-000000000007\ntitle: line\\none \\\\ two\n"));
    assert_eq!(text.lines().count(), 19);
    assert_eq!(unescape_line_value("line\\none \\\\ two").as_deref(), Some("line\none \\ two"));
    assert_eq!(unescape_line_value("bad \\x"), None);
}

/// Item 8: the README carries the `G_Eh` sentence and the `kind` caveat verbatim; the stale list
/// appears only when there is one.
#[test]
fn the_readme_carries_the_verbatim_sentences() {
    let plain = readme("Sultones", "2026-12-14 10:00:00", &[]);
    assert!(plain.contains(G_SENTENCE) && plain.contains(KIND_CAVEAT));
    assert!(plain.contains("re-seed it from the latest\nexported INDEX.csv"));
    assert!(!plain.contains(STALE_HEADING));
    let stale = readme("Sultones", "t", &[("E4-262".into(), StaleReason::OldParserVersion)]);
    assert!(stale.contains(STALE_HEADING) && stale.contains("E4-262  old_parser_version\n"));
}

// --- Part B: the Part A verifier's findings ------------------------------------------------------

/// MED-1 (Part A verifier): the `INDEX.csv` header is ADR-021 B12 item 5's list, spelled here as a
/// literal — not read from the constant that writes it. NEGATIVE CONTROL: swap the `G_Eh` / `H_Eh`
/// labels in `INDEX_COLUMNS` → red at `[ctl:index_header_pin]` (and every export fails its
/// post-condition, `[ctl:index_by_name]` below).
#[test]
fn the_index_header_is_the_adr_list() {
    let adr_item_5 = [
        "code", "job_id", "title", "group", "status", "method", "E_Eh", "G_Eh", "H_Eh", "ZPE_Eh", "T_K", "n_imag", "converged", "constrained", "kind",
        "created_utc", "completed_utc", "path", "files",
    ];
    assert_eq!(INDEX_COLUMNS, adr_item_5, "[ctl:index_header_pin]");
}

/// MED-1 (Part A verifier): the post-condition reads each written value by the column name the file
/// carries, so a label written over the wrong column — the writer's values in order, but the header
/// saying `H_Eh` where the free energy is — fails, naming the column. NEGATIVE CONTROL: look a name up
/// in `INDEX_COLUMNS` instead of in the file's own names → red at `[ctl:index_by_name]`.
#[test]
fn a_label_over_the_wrong_column_fails_the_row_check() {
    let f = facts("t", Some(-1.5));
    let values: Vec<String> = row_values(&f, Some(3)).to_vec();
    let names: Vec<String> = INDEX_COLUMNS.iter().map(|n| n.to_string()).collect();
    assert_eq!(crate::commands::si_export::verify::check_row(&names, &values, &f, Some(3), false), Ok(()), "the honest row passes");

    let mut swapped = names.clone();
    swapped.swap(7, 8);
    assert_eq!(&swapped[7..9], ["H_Eh", "G_Eh"]);
    let got = crate::commands::si_export::verify::check_row(&swapped, &values, &f, Some(3), false);
    assert!(matches!(&got, Err(m) if m.starts_with("column G_Eh")), "[ctl:index_by_name] {got:?}");
}

/// LOW-3 (Part A verifier): the SI predicates cut a `#` comment before tokenising — `! Opt # OptTS`
/// is `min`, a commented `IRC` / `MD` / `Constraints` does not count, and `method` carries no
/// comment. The shared `results::bang_lines_have_token` (which routes parsing) is NOT changed: it
/// still sees the commented token. NEGATIVE CONTROL: make `without_comments` return its input →
/// red at `[ctl:si_comment]`.
#[test]
fn the_si_predicates_ignore_comments() {
    assert_eq!(kind_of(true, "! r2SCAN-3c Opt # OptTS next time\n"), Some(Kind::Min), "[ctl:si_comment] kind");
    assert_eq!(kind_of(true, "! r2SCAN-3c OptTS # TS search\n"), Some(Kind::Ts), "a real OptTS before the comment");
    assert!(!is_irc("! XTB Opt # IRC afterwards\n"), "[ctl:si_comment] IRC");
    assert!(!is_md("! XTB Opt # then MD\n"), "[ctl:si_comment] MD");
    assert!(!has_geom_constraints("! Opt\n%geom MaxIter 50 # Constraints later\nend\n"), "constrained (already cut)");
    assert_eq!(method_of("! r2SCAN-3c Opt # was OptTS\n!Freq#x\n"), "r2SCAN-3c Opt Freq", "[ctl:si_comment] method");
    assert_eq!(without_comments("a # b\n# c\nd"), "a \n\nd");
    assert!(crate::results::bang_lines_have_token("! Opt # OptTS\n", "OptTS"), "the shared parser-side tokenizer is unchanged (a known difference)");
}

// --- Part B verifier LOW-4: `check_index` reads by the header's names ------------------------------

/// LOW-4 (Part B verifier): `by_name` finds a value by the column name the file carries — a header
/// whose columns are in another order still yields the right value, a repeated or missing name is an
/// error. The `INDEX.csv` header must equal [`INDEX_COLUMNS`] before `check_index` reads a row, so this
/// is where a positional read and a by-name read are told apart. NEGATIVE CONTROL: read `values[0]`
/// (or any fixed position) instead of the named column → red at `[ctl:index_by_name_rest]` (the
/// permuted header: position 0 is `job_id` there, the positional read returns `J`, not `C`).
#[test]
fn a_value_is_read_by_the_columns_own_name() {
    use crate::commands::si_export::verify::by_name;
    let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let (names, values) = (s(&["job_id", "code", "title"]), s(&["J", "C", "T"]));
    assert_eq!(by_name(&names, &values, "code"), Ok("C"), "[ctl:index_by_name_rest]");
    assert_eq!(by_name(&names, &values, "title"), Ok("T"));
    assert!(by_name(&names, &values, "path").is_err(), "an absent name");
    assert!(by_name(&s(&["code", "code"]), &s(&["a", "b"]), "code").is_err(), "a repeated name");
}

/// A scratch `INDEX.csv` holding the rows of `facts` (the honest writer's text), read by `check_index`.
fn index_check(tag: &str, facts: &[JobFacts], make_dirs: &[&str]) -> Result<(), String> {
    let root = std::env::temp_dir().join(format!("orcastudio-si-index-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for d in make_dirs {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let rows: Vec<[String; 19]> = facts.iter().map(|f| row_values(f, if matches!(f.placement, Placement::Dir(_)) { Some(0) } else { None })).collect();
    std::fs::write(root.join("INDEX.csv"), index_csv(&rows)).unwrap();
    let copies = facts
        .iter()
        .filter(|f| matches!(f.placement, Placement::Dir(_)))
        .map(|f| (f.job_id.clone(), crate::commands::export::JobCopy { copied: vec![], failed: vec![] }))
        .collect();
    let got = crate::commands::si_export::verify::check_index(&root, facts, &copies);
    let _ = std::fs::remove_dir_all(&root);
    got
}

/// LOW-4: two rows holding one code are refused, the code read from the `code` column; and a path not
/// named after the row's code is refused, naming that code. NEGATIVE CONTROL: look the value up under
/// `"job_id"` instead of `"code"` in `check_index` → red at `[ctl:index_by_name_rest]` (the jobs'
/// ids differ, so no duplicate is seen; the path message names the job id, not the code).
#[test]
fn check_index_reads_the_code_column_by_name() {
    let mut a = facts("a", None);
    a.placement = Placement::Dirless;
    let mut b = a.clone();
    b.job_id = "00000000-0000-4000-8000-000000000008".into();
    assert_eq!(index_check("ok", &[a.clone()], &[]), Ok(()), "the honest index passes");
    let twice = index_check("twice", &[a.clone(), b], &[]);
    assert!(matches!(&twice, Err(m) if m.contains("code E1-007 appears twice")), "[ctl:index_by_name_rest] {twice:?}");

    let mut c = facts("c", None);
    c.placement = Placement::Dir("e1/E9-001_x_00000000".into());
    let named = index_check("path", &[c], &["e1/E9-001_x_00000000"]);
    assert!(matches!(&named, Err(m) if m.contains("named after code E1-007")), "[ctl:index_by_name_rest] {named:?}");
}
