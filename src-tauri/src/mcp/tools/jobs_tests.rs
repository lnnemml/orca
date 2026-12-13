//! Tests for `list_jobs` and `get_job` (ADR-027 decision 7; M2 amendment, items 7 and 8).

use super::jobs::{
    get_job, list_jobs, JobFilter, ERROR_EXCERPT_BYTES, LIST_JOBS_MAX, SOURCE_NOTE_LIST_BYTES, SOURCE_NOTE_VIEW_BYTES, SOURCE_REF_LIST_BYTES, SOURCE_REF_VIEW_BYTES, TITLE_MAX_BYTES, WITHHELD,
};
use super::test_support::{assert_fits, largest_get_job, largest_list_jobs, unitless_numeric_keys, JobRow, WATER_COORDS, WATER_INPUT};
use super::{result_text, ToolError};
use crate::mcp::test_db::TestDb;
use crate::models::job::{JobOrigin, JobStatus};


fn json_of<T: serde::Serialize>(v: &T) -> String {
    result_text(v).unwrap()
}

/// No coordinate of the input appears anywhere in the serialised view, and no `* xyz 0 1` line does
/// (the words "`* xyz` line" in the charge source are not the line).
fn assert_no_coordinates(json: &str, tag: &str) {
    for c in WATER_COORDS {
        assert!(!json.contains(c), "{tag}: the view carries the coordinate {c}: {json}");
    }
    assert!(!json.contains("* xyz 0 1"), "{tag}: the view carries the `* xyz` line: {json}");
}

/// The projection carries the built header (`%maxcore` from the strict reader, `%pal nprocs` from the
/// display-only list) and
/// the atom count, never the block. NEGATIVE CONTROLS: the view carries `input_content`
/// (`ctl:get_job_input`), or the header is built from the whole input (`ctl:get_job_header`) → red.
#[test]
fn get_job_never_carries_the_coordinate_block() {
    let db = TestDb::new("tools-get-job");
    JobRow { input: WATER_INPUT, energy: Some(-76.4089), ..JobRow::new("w") }.insert(&db.conn);
    // Served, never refused: a refusal here means the tripwire caught a leak in the view.
    let view = get_job(&db.conn, "w").expect("[ctl:get_job_input] the view is served with no coordinate");
    let json = json_of(&view);
    assert_no_coordinates(&json, "[ctl:get_job_input]");
    assert_eq!(
        view.header.as_deref(),
        Some("! B3LYP def2-SVP Opt\n%maxcore 2000\n%pal\n  nprocs 4\nend"),
        "[ctl:get_job_header] the header without the block"
    );
    assert_eq!(view.header_withheld, None);
    assert_eq!(view.atom_count, Some(3));
    assert_eq!((view.charge_mult.charge, view.charge_mult.multiplicity), (Some(0), Some(1)));
    assert!(view.charge_mult.source.contains("`* xyz` line of job w"), "{}", view.charge_mult.source);
    assert_eq!(view.energy_eh, Some(-76.4089));
    assert!(!json.contains("scene"), "no scene field: {json}");
}

/// The round-2 shapes (from the manual: `coordinates.md.txt:228`, `counterpoise.md.txt:126`,
/// `population.md.txt:904`) under the built header: a second job, and `%coords` blocks with
/// Cartesian, internal, fragment-labelled, ghost and comma-separated rows, plus a stray ghost row
/// after the main block. Each is a marker; no coordinate is served. (The round-2 filter controls
/// `get_job_postcondition`, `get_job_classifier` and `coord_line_widened` are retired with the filter;
/// `ctl:build_bypass` in `header_view_tests.rs` covers these inputs too.)
#[test]
fn geometry_constructs_never_reach_the_header() {
    let db = TestDb::new("tools-get-job-second");
    let tail = "* xyz 0 1\nH 0 0 0\nH 0 0 0.74\n*\n";
    let inputs = [
        ("two", format!("{WATER_INPUT}\n$new_job\n! B3LYP def2-SVP SP\n* xyz 0 1\nO 0.000000 0.000000 0.117790\n*\n")),
        ("cart", format!("! SP\n%coords\n Coords\n  H 0.000000 0.755453 -0.471161\n end\nend\n{tail}")),
        ("internal", format!("! SP\n%coords\n CTyp internal\n Coords\n  O 0 0 0 0.0 0.0 0.0\n  H 1 2 0 0.755453 104.471280 0\n end\nend\n{tail}")),
        ("fragment", format!("! SP\n%coords\n Coords\n  O(1) 0.0 0.0 0.117790\n end\nend\n{tail}")),
        ("ghost", format!("! SP\n%coords\n Coords\n  H: 0.0 0.755453 -0.471161\n  O : 0.0 0.0 0.117790\n end\nend\n{tail}")),
        ("comma", format!("! SP\n%coords\n Coords\n  H 0.000000,0.755453,-0.471161\n end\nend\n{tail}")),
        ("stray", "! SP\n* xyz 0 1\nH 0 0 0\nH 0 0 0.74\n*\nH: 0.0 0.755453 -0.471161\n".to_string()),
    ];
    for (id, input) in &inputs {
        JobRow { input, ..JobRow::new(id) }.insert(&db.conn);
        let view = get_job(&db.conn, id).unwrap();
        assert_no_coordinates(&json_of(&view), id);
        let header = view.header.unwrap_or_else(|| panic!("{id}: a built header"));
        assert!(header.contains("not shown"), "{id}: a marker in:\n{header}");
    }
}

#[test]
fn get_job_shows_notices_reasons_and_mcp_fields() {
    let db = TestDb::new("tools-get-job-mcp");
    let g = crate::mcp::test_db::grant(&db.conn, 5, 2);
    db.job("m", "queued", Some(&g.id));
    db.conn
        .execute(
            "UPDATE jobs SET mcp_state = 'submitting', mcp_reasons = ?1, error_message = ?2 WHERE id = 'm'",
            rusqlite::params![r#"[{"row":"P4","message":"memory unknown"}]"#, "e".repeat(10_000)],
        )
        .unwrap();
    let view = get_job(&db.conn, "m").unwrap();
    assert_eq!(view.origin, JobOrigin::Mcp);
    assert_eq!(view.grant_id.as_deref(), Some(g.id.as_str()));
    assert_eq!(view.mcp_state.as_deref(), Some("submitting"));
    assert_eq!(view.mcp_reasons.len(), 1);
    assert_eq!(view.mcp_reasons[0].row, "P4");
    assert!(view.notices.iter().any(|n| n.contains("Claude is submitting")), "{:?}", view.notices);
    assert!(view.error_truncated);
    // `! SP` with no block: no header, no atom count, a charge error — each a kind, no source text.
    assert_eq!((view.header, view.atom_count), (None, None));
    assert_eq!(view.charge_mult.error.as_deref(), Some("no `* xyz <charge> <multiplicity>` line"));
    assert_eq!(view.header_withheld.as_deref(), Some("the coordinate block: no `* xyz <charge> <multiplicity>` line"));

    match get_job(&db.conn, "nope") {
        Err(ToolError::Refused(why)) => assert!(why.contains("nope"), "{why}"),
        other => panic!("a missing job is refused: {other:?}"),
    }
}

/// A line of control characters is a parser refusal: a marker with its line, served, small.
#[test]
fn a_line_of_control_characters_is_a_marker() {
    let db = TestDb::new("tools-get-job-control");
    let input = format!("! SP\n# {}\n* xyz 0 1\nH 0 0 0\nH 0 0 0.74\n*\n", "\u{1}".repeat(20_000));
    JobRow { input: &input, ..JobRow::new("ctl") }.insert(&db.conn);
    let view = get_job(&db.conn, "ctl").expect("served");
    assert_eq!(view.header.as_deref(), Some("! SP\n# line 2: outside the header grammar (unsupported character U+0001), not shown"));
    assert_fits(&view, "control characters");
}

/// The largest `get_job` fits: a built header of 1,500 named keys (about 45,000 bytes before its
/// cut), a 50,000-character error and 100 long reasons. NEGATIVE CONTROL (`ctl:get_job_cap`): drop
/// the header cut → red.
#[test]
fn the_largest_get_job_fits_under_the_cap() {
    let db = TestDb::new("tools-get-job-big");
    largest_get_job(&db.conn, "big");
    let view = get_job(&db.conn, "big").expect("[ctl:get_job_cap] the largest get_job is served");
    assert_fits(&view, "[ctl:get_job_cap]");
    assert!(view.header_truncated && view.error_truncated && view.title_truncated);
    assert!(view.mcp_reasons_note.as_deref().is_some_and(|n| n.contains("80 more")));
}

/// Four jobs across statuses, origins and groups.
fn four(db: &TestDb) {
    db.conn.execute_batch("INSERT INTO groups (id, name) VALUES ('g1', 'one'), ('g2', 'two');").unwrap();
    for (id, status, origin, group, at) in [
        ("a", "parsed", "user", Some("g1"), "2026-11-20 10:00:01"),
        ("b", "failed", "mcp", None, "2026-11-20 10:00:02"),
        ("c", "failed", "user", Some("g1"), "2026-11-20 10:00:03"),
        ("d", "parsed", "mcp", Some("g2"), "2026-11-20 10:00:04"),
    ] {
        JobRow { status, origin, group_id: group, created_at: at, ..JobRow::new(id) }.insert(&db.conn);
    }
}

fn ids(db: &TestDb, filter: JobFilter) -> Vec<String> {
    list_jobs(&db.conn, &filter, None, None).unwrap().jobs.into_iter().map(|j| j.id).collect()
}

/// Each filter narrows the list, and all given must match. NEGATIVE CONTROLS: ignore the status
/// filter (`ctl:list_jobs_status`), the origin filter (`ctl:list_jobs_origin`) or the group filter
/// (`ctl:list_jobs_group`) → red.
#[test]
fn list_jobs_filters_by_status_origin_and_group() {
    let db = TestDb::new("tools-list-filter");
    four(&db);
    let f = |status: Option<&str>, origin: Option<&str>, group: Option<&str>| JobFilter {
        status: status.map(str::to_string),
        origin: origin.map(str::to_string),
        group_id: group.map(str::to_string),
    };
    assert_eq!(ids(&db, f(None, None, None)), ["d", "c", "b", "a"], "newest first");
    assert_eq!(ids(&db, f(Some("failed"), None, None)), ["c", "b"], "[ctl:list_jobs_status]");
    assert_eq!(ids(&db, f(None, Some("mcp"), None)), ["d", "b"], "[ctl:list_jobs_origin]");
    assert_eq!(ids(&db, f(None, None, Some("g1"))), ["c", "a"], "[ctl:list_jobs_group]");
    assert_eq!(ids(&db, f(Some("parsed"), Some("mcp"), None)), ["d"]);
    let page = list_jobs(&db.conn, &f(Some("failed"), None, None), None, None).unwrap();
    assert_eq!(page.total_count, 2);
    assert_eq!(page.jobs[0].status, JobStatus::Failed);

    for bad in [f(Some("done"), None, None), f(None, Some("claude"), None)] {
        assert!(matches!(list_jobs(&db.conn, &bad, None, None), Err(ToolError::Refused(_))), "{bad:?}");
    }
}

/// Paging: `limit` rows from `offset`, `next_offset` until the last page; the limit is clamped.
/// NEGATIVE CONTROLS: ignore the offset (`ctl:list_jobs_offset`) or the limit
/// (`ctl:list_jobs_limit`) → red.
#[test]
fn list_jobs_pages_with_offset_and_next_offset() {
    let db = TestDb::new("tools-list-page");
    for i in 0..45 {
        let id = format!("j{i:02}");
        let at = format!("2026-11-20 10:{:02}:00", i);
        JobRow { created_at: &at, ..JobRow::new(&id) }.insert(&db.conn);
    }
    let first = list_jobs(&db.conn, &JobFilter::default(), None, Some(20)).unwrap();
    assert_eq!(first.jobs.len(), 20, "[ctl:list_jobs_limit]");
    assert_eq!((first.jobs[0].id.as_str(), first.next_offset, first.total_count), ("j44", Some(20), 45));
    let second = list_jobs(&db.conn, &JobFilter::default(), first.next_offset, Some(20)).unwrap();
    assert_eq!(second.jobs[0].id, "j24", "[ctl:list_jobs_offset] the second page starts after the first");
    let last = list_jobs(&db.conn, &JobFilter::default(), Some(40), Some(20)).unwrap();
    assert_eq!(last.jobs.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["j04", "j03", "j02", "j01", "j00"], "[ctl:list_jobs_offset]");
    assert_eq!(last.next_offset, None);
    let clamped = list_jobs(&db.conn, &JobFilter::default(), None, Some(1000)).unwrap();
    assert_eq!((clamped.limit, clamped.jobs.len()), (LIST_JOBS_MAX, LIST_JOBS_MAX as usize), "[ctl:list_jobs_limit]");
}

/// The largest page fits: 80 jobs with 36-character ids, group and profile ids, 5,000-character
/// titles and errors, asked for 1000 at once. NEGATIVE CONTROLS: lift the page cap
/// (`ctl:list_jobs_cap_page`), drop the title cut (`ctl:list_jobs_cap_title`) or the error cut
/// (`ctl:list_jobs_cap_error`) → red.
#[test]
fn the_largest_list_jobs_page_fits_under_the_cap() {
    let db = TestDb::new("tools-list-big");
    largest_list_jobs(&db.conn);
    let page = list_jobs(&db.conn, &JobFilter::default(), None, Some(1000)).expect("[ctl:list_jobs_cap] the largest page is served");
    assert_fits(&page, "[ctl:list_jobs_cap]");
    assert_eq!(page.jobs.len(), LIST_JOBS_MAX as usize);
    let row = &page.jobs[0];
    assert!(row.title.len() <= TITLE_MAX_BYTES && row.title_truncated, "[ctl:list_jobs_cap_title]");
    assert!(row.error_excerpt.as_ref().is_some_and(|e| e.len() <= ERROR_EXCERPT_BYTES) && row.error_truncated, "[ctl:list_jobs_cap_error]");
}

/// Rule #11 on the job tools: every numeric field names its unit, or is a count or an index.
#[test]
fn job_tool_numbers_carry_their_units() {
    let db = TestDb::new("tools-jobs-units");
    JobRow { input: WATER_INPUT, energy: Some(-76.4), ..JobRow::new("w") }.insert(&db.conn);
    db.conn.execute("UPDATE jobs SET wall_time = 12.5 WHERE id = 'w'", []).unwrap();
    // ADR-024 o28: `run_s` is a number in both tools and carries the `_s` suffix (rule #11).
    // NEGATIVE CONTROL (`ctl:run_s_suffix`): rename the field `run_seconds` → the walk names it → red.
    set_pair(&db.conn, "w", Some(("2026-12-11 08:00:00", Some("2026-12-11 08:00:13"), "server")));
    let allow = ["charge", "multiplicity", "offset", "limit", "next_offset"];
    let view = serde_json::to_value(get_job(&db.conn, "w").unwrap()).unwrap();
    assert_eq!(unitless_numeric_keys(&view, &allow), Vec::<String>::new(), "[ctl:run_s_suffix] get_job");
    assert!(view["wall_time_s"].is_number() && view["energy_eh"].is_number() && view["run_s"].is_number());
    let page = serde_json::to_value(list_jobs(&db.conn, &JobFilter::default(), None, None).unwrap()).unwrap();
    assert_eq!(unitless_numeric_keys(&page, &allow), Vec::<String>::new(), "[ctl:run_s_suffix] list_jobs");
    assert!(page["jobs"][0]["run_s"].is_number());
}

/// A job's run-time pair as stored (`(start, end, clock)`), or none.
fn set_pair(conn: &rusqlite::Connection, id: &str, pair: Option<(&str, Option<&str>, &str)>) {
    let (start, end, clock) = match pair {
        Some((s, e, c)) => (Some(s), e, Some(c)),
        None => (None, None, None),
    };
    conn.execute(
        "UPDATE jobs SET run_started_at = ?1, run_ended_at = ?2, run_clock = ?3 WHERE id = ?4",
        rusqlite::params![start, end, clock, id],
    )
    .unwrap();
}

/// ADR-024 o28 item 6: `get_job` serves the pair, its clock and `run_s`; `list_jobs` serves `run_s`
/// only. A start alone has no `run_s`; no pair is all null; a `run_s` past 9,999,999 is null. The keys
/// are always present. NEGATIVE CONTROLS (`ctl:run_fields`): serve `run_s: None` in either tool, or
/// `run_clock: None` in `get_job` → red.
#[test]
fn the_job_tools_serve_the_run_times() {
    let db = TestDb::new("tools-run-times");
    for (id, at) in [("both", "2026-11-20 10:00:04"), ("start", "2026-11-20 10:00:03"), ("none", "2026-11-20 10:00:02"), ("far", "2026-11-20 10:00:01")] {
        JobRow { created_at: at, ..JobRow::new(id) }.insert(&db.conn);
    }
    set_pair(&db.conn, "both", Some(("2026-12-11 08:00:00", Some("2026-12-11 09:01:05"), "server")));
    set_pair(&db.conn, "start", Some(("2026-12-11 08:00:00", None, "laptop")));
    set_pair(&db.conn, "far", Some(("2026-01-01 00:00:00", Some("2026-12-31 00:00:00"), "server")));

    let v = get_job(&db.conn, "both").unwrap();
    assert_eq!(
        (v.run_started_at_utc.as_deref(), v.run_ended_at_utc.as_deref(), v.run_clock.as_deref(), v.run_s),
        (Some("2026-12-11 08:00:00"), Some("2026-12-11 09:01:05"), Some("server"), Some(3_665)),
        "[ctl:run_fields] get_job"
    );
    let v = get_job(&db.conn, "start").unwrap();
    assert_eq!((v.run_started_at_utc.as_deref(), v.run_ended_at_utc, v.run_clock.as_deref(), v.run_s), (Some("2026-12-11 08:00:00"), None, Some("laptop"), None));
    let v = get_job(&db.conn, "none").unwrap();
    assert_eq!((v.run_started_at_utc, v.run_ended_at_utc, v.run_clock, v.run_s), (None, None, None, None));
    assert_eq!(get_job(&db.conn, "far").unwrap().run_s, None, "past 9,999,999 s: null");
    let json: serde_json::Value = serde_json::from_str(&json_of(&get_job(&db.conn, "none").unwrap())).unwrap();
    for key in ["run_started_at_utc", "run_ended_at_utc", "run_clock", "run_s"] {
        assert!(json.get(key).is_some_and(serde_json::Value::is_null), "get_job always serves `{key}`");
    }

    let page = list_jobs(&db.conn, &JobFilter::default(), None, None).unwrap();
    let run_s: Vec<(&str, Option<i64>)> = page.jobs.iter().map(|j| (j.id.as_str(), j.run_s)).collect();
    assert_eq!(run_s, [("both", Some(3_665)), ("start", None), ("none", None), ("far", None)], "[ctl:run_fields] list_jobs");
    let row: serde_json::Value = serde_json::from_str(&json_of(&page.jobs[1])).unwrap();
    assert!(row.get("run_s").is_some_and(serde_json::Value::is_null), "list_jobs always serves `run_s`");
    assert!(row.get("run_clock").is_none() && row.get("run_started_at_utc").is_none(), "list_jobs serves run_s only");
}

/// ADR-027 M4c amendment, item 5: both job tools serve `requested_target`, the stored `mcp_target`,
/// beside `target_profile_id` (the submit's profile): an unsubmitted uni draft reads
/// `requested_target = "uni"` and `target_profile_id = null`; a local one reads `"local"`; a user job
/// and an MCP job from before v25 read null. NEGATIVE CONTROL (`ctl:requested_target`): serve
/// `requested_target: None` (or drop the field) in either projection → red.
#[test]
fn both_job_tools_serve_the_requested_target() {
    let db = TestDb::new("tools-requested-target");
    JobRow { status: "draft", origin: "mcp", ..JobRow::new("uni-draft") }.insert(&db.conn);
    JobRow { status: "draft", origin: "mcp", ..JobRow::new("local-draft") }.insert(&db.conn);
    JobRow { status: "draft", origin: "mcp", ..JobRow::new("legacy") }.insert(&db.conn);
    JobRow { status: "draft", ..JobRow::new("user") }.insert(&db.conn);
    db.conn.execute("UPDATE jobs SET mcp_target = 'uni' WHERE id = 'uni-draft'", []).unwrap();
    db.conn.execute("UPDATE jobs SET mcp_target = 'local' WHERE id = 'local-draft'", []).unwrap();

    let want = [("uni-draft", Some("uni")), ("local-draft", Some("local")), ("legacy", None), ("user", None)];
    for (id, target) in want {
        let view = get_job(&db.conn, id).unwrap();
        assert_eq!(view.requested_target.as_deref(), target, "[ctl:requested_target] get_job {id}");
        assert_eq!(view.target_profile_id, None, "{id} was never submitted");
        let json = serde_json::to_value(&view).unwrap();
        assert!(json.as_object().unwrap().contains_key("requested_target"), "[ctl:requested_target] get_job serves the key");
    }
    let page = list_jobs(&db.conn, &JobFilter::default(), None, None).unwrap();
    for (id, target) in want {
        let row = page.jobs.iter().find(|j| j.id == id).unwrap();
        assert_eq!(row.requested_target.as_deref(), target, "[ctl:requested_target] list_jobs {id}");
    }
    let json = serde_json::to_value(&page).unwrap();
    assert!(json["jobs"][0].as_object().unwrap().contains_key("requested_target"), "[ctl:requested_target] list_jobs serves the key");
}

/// Insert `row`, then write its ADR-031 lineage columns by UPDATE (the CHECKs refuse a note beside a
/// ref). Test code only: the production writers are pinned by `lineage::writer_tests`, whose scan reads
/// every non-`_tests.rs` source, so `JobRow` itself does not write these columns.
fn stamped(conn: &rusqlite::Connection, row: JobRow, source_ref: Option<&str>, source_note: Option<&str>) {
    row.insert(conn);
    conn.execute("UPDATE jobs SET source_ref = ?1, source_note = ?2 WHERE id = ?3", rusqlite::params![source_ref, source_note, row.id]).unwrap();
}

/// A Recorded ref as the writers stamp it (`job:<id>/neb:4`), an Unrecorded note as `stamp_for` words
/// it, and a job with neither.
const REF: &str = "job:11111111-2222-3333-4444-555555555555/neb:4";
const NOTE: &str = "atom 9 (I) lies 1.0e-3 Å from `job:11111111-2222-3333-4444-555555555555/neb:4`";

/// A Recorded job (`source_ref`, with its `source_job_id`), an Unrecorded one (`source_note`) and a
/// None one, through both tools (ADR-031 L5; ADR-027 amendment 2): the values, the nulls, the keys
/// always present, and no `source_job_id` (the ADR lists two fields). NEGATIVE CONTROLS
/// (`ctl:lineage_values`): serve `None` for either field, or drop one from either projection → red.
#[test]
fn both_job_tools_serve_the_lineage_fields() {
    let db = TestDb::new("tools-lineage-fields");
    JobRow::new("src").insert(&db.conn);
    stamped(&db.conn, JobRow { created_at: "2026-11-20 10:00:03", ..JobRow::new("rec") }, Some(REF), None);
    db.conn.execute("UPDATE jobs SET source_job_id = 'src' WHERE id = 'rec'", []).unwrap();
    stamped(&db.conn, JobRow { created_at: "2026-11-20 10:00:02", ..JobRow::new("unrec") }, None, Some(NOTE));
    JobRow { created_at: "2026-11-20 10:00:01", ..JobRow::new("none") }.insert(&db.conn);

    let want = [("rec", Some(REF), None), ("unrec", None, Some(NOTE)), ("none", None, None)];
    let page = list_jobs(&db.conn, &JobFilter::default(), None, None).unwrap();
    for (id, source_ref, source_note) in want {
        let view = get_job(&db.conn, id).unwrap();
        assert_eq!((view.source_ref.as_deref(), view.source_note.as_deref()), (source_ref, source_note), "[ctl:lineage_values] get_job {id}");
        assert!(view.withheld_fields.is_empty(), "a real ref and a real note are served as they are: {id}");
        let row = page.jobs.iter().find(|j| j.id == id).unwrap();
        assert_eq!((row.source_ref.as_deref(), row.source_note.as_deref()), (source_ref, source_note), "[ctl:lineage_values] list_jobs {id}");
        assert!(row.withheld_fields.is_empty(), "{id}");

        for json in [serde_json::to_value(&view).unwrap(), serde_json::to_value(row).unwrap()] {
            let keys = json.as_object().unwrap();
            assert!(keys.contains_key("source_ref") && keys.contains_key("source_note"), "[ctl:lineage_values] the keys are always served: {id}");
            assert!(!keys.contains_key("source_job_id"), "source_job_id is not exposed: {id}");
        }
    }
}

/// A long SMILES ref and a 500-byte note of `"` (2 bytes each escaped). In `list_jobs` each is cut to
/// the page budget, ending in `…` (so a cut ref does not parse as one). In `get_job` **the ref comes
/// back whole** (Anton, 2026-12-11): a 1,000-character SMILES ref of `"` — the most a valid ref can
/// serialise to, 2,007 bytes — equals the stored text; only a ref past anything valid (a tampered
/// column) is cut to `SOURCE_REF_VIEW_BYTES`; the note is cut to 500. A real 60-byte ref is whole
/// in both. NEGATIVE CONTROLS (`ctl:lineage_clip`): drop the list cut for the ref or the note, or the
/// get_job note cut → red; `ctl:lineage_full_ref`: reinstate a 160-byte cut on the get_job ref → red.
#[test]
fn a_long_ref_and_a_long_note_are_cut_in_list_jobs_and_the_ref_is_whole_in_get_job() {
    let db = TestDb::new("tools-lineage-clip");
    let valid_ref = format!("smiles:{}", "\"".repeat(1000));
    let tampered = format!("smiles:{}", "\"".repeat(2000));
    let long_note = "\"".repeat(500);
    stamped(&db.conn, JobRow { created_at: "2026-11-20 10:00:04", ..JobRow::new("ref") }, Some(&valid_ref), None);
    stamped(&db.conn, JobRow { created_at: "2026-11-20 10:00:03", ..JobRow::new("note") }, None, Some(&long_note));
    stamped(&db.conn, JobRow { created_at: "2026-11-20 10:00:02", ..JobRow::new("fits") }, Some(REF), None);
    stamped(&db.conn, JobRow { created_at: "2026-11-20 10:00:01", ..JobRow::new("tampered") }, Some(&tampered), None);
    let serialised = |s: &Option<String>| s.as_deref().map_or(0, |t| result_text(&t).unwrap().len() - 2);
    let cut = |s: &Option<String>, max: usize| s.as_deref().is_some_and(|t| t.ends_with('…')) && serialised(s) <= max && serialised(s) > max - 6;

    let page = list_jobs(&db.conn, &JobFilter::default(), None, None).unwrap();
    assert!(cut(&page.jobs[0].source_ref, SOURCE_REF_LIST_BYTES), "[ctl:lineage_clip] list_jobs ref");
    assert!(cut(&page.jobs[1].source_note, SOURCE_NOTE_LIST_BYTES), "[ctl:lineage_clip] list_jobs note");
    assert_eq!(get_job(&db.conn, "ref").unwrap().source_ref.as_deref(), Some(valid_ref.as_str()), "[ctl:lineage_full_ref] get_job serves a valid ref whole");
    assert!(cut(&get_job(&db.conn, "note").unwrap().source_note, SOURCE_NOTE_VIEW_BYTES), "[ctl:lineage_clip] get_job note");
    assert!(cut(&get_job(&db.conn, "tampered").unwrap().source_ref, SOURCE_REF_VIEW_BYTES), "a ref past anything valid is bounded");
    // A canonical job ref is not cut in either tool, and the longest mode ref fits the list budget.
    assert_eq!(page.jobs[2].source_ref.as_deref(), Some(REF));
    assert_eq!(get_job(&db.conn, "fits").unwrap().source_ref.as_deref(), Some(REF));
    let mode = "job:11111111-2222-3333-4444-555555555555/mode:12:+0.30000000000000004";
    assert!(mode.len() <= SOURCE_REF_LIST_BYTES, "the longest mode ref ({} bytes) fits the list budget", mode.len());
}

/// The largest page with the lineage fields and `run_s` fits, **on the worst row** (verifier LOW,
/// 2026-12-11; ADR-024 o28 item 6): the cap test's 80 jobs with `started_at`/`completed_at` set, status
/// `cancelling` (with the remote triple the v20 CHECK needs), a title of exactly 120 bytes and an error
/// of exactly 240 (so their `_truncated` flags are `false`, one byte longer than `true`), an energy of
/// 24 characters (the longest an `f64` serialises to, L5 LOW C), the lineage field at its full 80 bytes
/// of ASCII (no escapes, so the cut leaves all 80), and `run_s` at its largest served value, 9,999,999
/// (7 digits). One page of notes, one of refs. The sizes are pinned (o28: ≤ 39,906) and printed
/// (`--nocapture`). NEGATIVE CONTROLS: raise the list budgets by 30 bytes (`ctl:lineage_cap_30`), or to
/// the `get_job` ones (`ctl:lineage_cap_note`, `ctl:lineage_cap_ref`) → the page is over the 40,000 cap,
/// red; lift `run_s`'s bound to `i64::MAX` (`ctl:run_s_bound`) → a 19-digit `run_s` from a bogus epoch
/// (seeded below) → over the cap, red.
#[test]
fn the_largest_list_jobs_page_with_lineage_fits_under_the_cap() {
    let db = TestDb::new("tools-list-big-lineage");
    largest_list_jobs(&db.conn);
    let energy = -1.234_567_890_123_456_7e-100_f64;
    assert_eq!(serde_json::to_string(&energy).unwrap().len(), 24, "the longest f64: {}", serde_json::to_string(&energy).unwrap());
    db.conn
        .execute(
            "UPDATE jobs SET started_at = '2026-11-20 10:00:00', completed_at = '2026-11-20 11:00:00', status = 'cancelling', \
             remote_host = 'uni', remote_job_dir = '/r/j', remote_socket = '/r/s.sock', \
             title = ?1, error_message = ?2, energy = ?3",
            rusqlite::params!["T".repeat(TITLE_MAX_BYTES), "E".repeat(ERROR_EXCERPT_BYTES), energy],
        )
        .unwrap();
    let none = list_jobs(&db.conn, &JobFilter::default(), None, Some(1000)).unwrap();
    assert!(!none.jobs[0].title_truncated && !none.jobs[0].error_truncated && none.jobs[0].status == JobStatus::Cancelling);

    // `run_s` at its largest served value on every row: 9,999,999 s.
    db.conn
        .execute("UPDATE jobs SET run_started_at = '2026-12-11 08:00:00', run_ended_at = '2027-04-06 01:46:39', run_clock = 'server'", [])
        .unwrap();
    let timed = list_jobs(&db.conn, &JobFilter::default(), None, Some(1000)).unwrap();
    assert_eq!(timed.jobs[0].run_s, Some(9_999_999));

    db.conn.execute("UPDATE jobs SET source_note = ?1", ["n".repeat(500)]).unwrap();
    let notes = list_jobs(&db.conn, &JobFilter::default(), None, Some(1000)).expect("[ctl:lineage_cap_note] the page is served");
    assert_fits(&notes, "[ctl:lineage_cap_note]");
    assert_eq!(notes.jobs.len(), LIST_JOBS_MAX as usize);

    let smiles = format!("smiles:{}", "C".repeat(993));
    db.conn.execute("UPDATE jobs SET source_note = NULL, source_ref = ?1", [&smiles]).unwrap();
    let refs = list_jobs(&db.conn, &JobFilter::default(), None, Some(1000)).expect("[ctl:lineage_cap_ref] the page is served");
    assert_fits(&refs, "[ctl:lineage_cap_ref]");
    let size = super::test_support::size_of;
    eprintln!(
        "list_jobs worst page: no lineage, no run_s {} bytes; with run_s {} bytes; maximal notes {} bytes; maximal refs {} bytes (cap 40000)",
        size(&none),
        size(&timed),
        size(&notes),
        size(&refs)
    );
    assert_eq!((size(&none), size(&timed), size(&notes), size(&refs)), (PAGE_NONE, PAGE_RUN_S, PAGE_WORST, PAGE_WORST), "the measured worst page");

    // A bogus far-future end (no TOTAL RUN TIME to cross-check it) is served as null, not 19 digits.
    db.conn.execute("UPDATE jobs SET run_ended_at = '9999-12-31 23:59:59'", []).unwrap();
    let bogus = list_jobs(&db.conn, &JobFilter::default(), None, Some(1000)).expect("[ctl:run_s_bound] the page is served");
    assert_eq!(bogus.jobs[0].run_s, None, "[ctl:run_s_bound]");
    assert_fits(&bogus, "[ctl:run_s_bound]");
}

/// The measured sizes of [`the_largest_list_jobs_page_with_lineage_fits_under_the_cap`]'s pages: no
/// lineage field and `run_s` null on every row; `run_s` at 7 digits; and either lineage field at its 80
/// bytes beside it (o28 item 6's figure, 39,266 + 640).
const PAGE_NONE: usize = 36_666;
const PAGE_RUN_S: usize = 36_786;
const PAGE_WORST: usize = 39_906;

/// ADR-031 L5 carried LOW A: in `list_jobs` the coordinate guard runs on the **whole** field before the
/// 80-byte clip. The fixture's coordinate row straddles the cut — the clipped text alone holds no
/// coordinate row (checked here), so a clip-then-guard order would serve the row's start. NEGATIVE
/// CONTROL (`ctl:guard_before_clip`): swap the two in `lineage_fields` (clip, then `guard.opt`) → the
/// partial row is served → red.
#[test]
fn the_list_guard_runs_before_the_clip() {
    use super::header_view::{coordinate_row, Field};
    let db = TestDb::new("tools-lineage-guard-before-clip");
    let straddling = format!("{}\nO 0.000000 0.000000 0.117790", "n".repeat(60));
    let clipped = super::clip(&straddling, SOURCE_NOTE_LIST_BYTES).0;
    assert!(clipped.contains("\nO 0.000000"), "the row starts before the cut: {clipped:?}");
    assert!(!clipped.lines().any(|l| coordinate_row(l, Field::Text)), "the clipped text alone holds no row: {clipped:?}");
    assert!(straddling.lines().any(|l| coordinate_row(l, Field::Text)), "the whole text does");
    stamped(&db.conn, JobRow { created_at: "2026-11-20 10:00:02", ..JobRow::new("note") }, None, Some(&straddling));
    let tampered = format!("job:{}\nO 0.000000 0.000000 0.117790", "x".repeat(60));
    stamped(&db.conn, JobRow { created_at: "2026-11-20 10:00:01", ..JobRow::new("ref") }, Some(&tampered), None);
    let page = list_jobs(&db.conn, &JobFilter::default(), None, None).unwrap();
    assert_eq!(page.jobs[0].source_note.as_deref(), Some(WITHHELD), "[ctl:guard_before_clip] note");
    assert_eq!(page.jobs[1].source_ref.as_deref(), Some(WITHHELD), "[ctl:guard_before_clip] ref");
}

/// The largest `get_job` still fits with a maximal note (500 bytes of `"`, served whole to its 500
/// budget) or a maximal valid SMILES ref (1,000 characters of `"`, served whole) beside the cap test's
/// header, error and reasons. This is a measurement, **not a guard**: the view has about 18 KB of
/// headroom and even an uncut tampered ref fits, so no negative control exists for the cap here; the
/// ref and note cuts are guarded by the clip test.
#[test]
fn the_largest_get_job_with_lineage_fits_under_the_cap() {
    let db = TestDb::new("tools-get-job-big-lineage");
    largest_get_job(&db.conn, "big");
    db.conn.execute("UPDATE jobs SET source_note = ?1 WHERE id = 'big'", ["\"".repeat(500)]).unwrap();
    let note = get_job(&db.conn, "big").expect("the largest get_job is served");
    assert_fits(&note, "the largest get_job fits");
    let smiles = format!("smiles:{}", "\"".repeat(1000));
    db.conn.execute("UPDATE jobs SET source_note = NULL, source_ref = ?1 WHERE id = 'big'", [&smiles]).unwrap();
    let r = get_job(&db.conn, "big").expect("the largest get_job is served");
    assert_fits(&r, "the largest get_job fits");
    assert_eq!(r.source_ref.as_deref(), Some(smiles.as_str()), "the whole ref is served");
    let size = super::test_support::size_of;
    eprintln!("lineage cap get_job: maximal note {} bytes, maximal ref {} bytes (cap 40000)", size(&note), size(&r));
}

/// A note and a ref holding a coordinate-like row, and the real note shapes (`mcp::assemble`,
/// `lineage::stamp_for`: numbers and labels, but never a label followed by three numbers).
const SHAPES: [&str; 4] =
    ["atom 3 lies 1.234e-3 Å from its source", "3 atoms, source 5", "atom 2 is Cl, source Br", "charge/multiplicity (0, 1), source (-1, 2)"];

fn lineage_guard_db(name: &str) -> TestDb {
    let db = TestDb::new(name);
    stamped(&db.conn, JobRow::new("note"), None, Some("the source differs:\nO 0.000000 0.000000 0.117790"));
    stamped(&db.conn, JobRow::new("ref"), Some("O 0.000000 0.000000 0.117790"), None);
    for (i, shape) in SHAPES.iter().enumerate() {
        stamped(&db.conn, JobRow::new(&format!("shape{i}")), None, Some(shape));
    }
    db
}

/// The coordinate guard covers both fields in `get_job`, as it covers `title`: a note or a ref holding
/// a coordinate-like row is replaced by [`WITHHELD`], named in `withheld_fields`, and the rest of the
/// view is served (the stored values are app-written, so this is the guard's reach, not an expected
/// case); the real note shapes are served as they are. NEGATIVE CONTROLS (`ctl:lineage_guard_note`,
/// `ctl:lineage_guard_ref`): skip `guard.opt` for the field → red (the whole-view backstop then
/// refuses the view).
#[test]
fn the_coordinate_guard_covers_the_lineage_fields_in_get_job() {
    let db = lineage_guard_db("tools-lineage-guard-get");
    let n = get_job(&db.conn, "note").expect("[ctl:lineage_guard_note] the guard withholds the field, not the view");
    assert_eq!((n.source_note.as_deref(), n.withheld_fields.as_slice()), (Some(WITHHELD), &["source_note".to_string()][..]), "[ctl:lineage_guard_note]");
    let r = get_job(&db.conn, "ref").expect("[ctl:lineage_guard_ref] the guard withholds the field, not the view");
    assert_eq!((r.source_ref.as_deref(), r.withheld_fields.as_slice()), (Some(WITHHELD), &["source_ref".to_string()][..]), "[ctl:lineage_guard_ref]");
    for (i, shape) in SHAPES.iter().enumerate() {
        let v = get_job(&db.conn, &format!("shape{i}")).unwrap();
        assert_eq!((v.source_note.as_deref(), v.withheld_fields.is_empty()), (Some(*shape), true), "shape{i} is served as it is");
    }
}

/// The same in `list_jobs`, which has no backstop: the field guard is the only check. NEGATIVE
/// CONTROLS: as above, `ctl:lineage_guard_list_note` and `ctl:lineage_guard_list_ref` → red.
#[test]
fn the_coordinate_guard_covers_the_lineage_fields_in_list_jobs() {
    let db = lineage_guard_db("tools-lineage-guard-list");
    let page = list_jobs(&db.conn, &JobFilter::default(), None, None).unwrap();
    let find = |id: &str| page.jobs.iter().find(|j| j.id == id).unwrap();
    let (n, r) = (find("note"), find("ref"));
    assert_eq!((n.source_note.as_deref(), n.withheld_fields.as_slice()), (Some(WITHHELD), &["source_note".to_string()][..]), "[ctl:lineage_guard_list_note]");
    assert_eq!((r.source_ref.as_deref(), r.withheld_fields.as_slice()), (Some(WITHHELD), &["source_ref".to_string()][..]), "[ctl:lineage_guard_list_ref]");
    for (i, shape) in SHAPES.iter().enumerate() {
        let row = find(&format!("shape{i}"));
        assert_eq!((row.source_note.as_deref(), row.withheld_fields.is_empty()), (Some(*shape), true), "shape{i} is served as it is");
    }
}

/// ADR-024 o29 item 7: `get_job` serves the automatic-retry links — `retried_as` on the lost original
/// (one probe on `jobs_one_retry`), `retry_of` on the retry — and null for every link whose job is
/// gone (the stored `retry_of_job_id` has no FK). NEGATIVE CONTROLS: `ctl:retried_as` — serve `None`
/// for `retried_as` → red; `ctl:retry_of_gone` — serve the stored id without the existence probe →
/// the deleted original is still named → red.
#[test]
fn get_job_links_a_lost_job_and_its_automatic_retry() {
    let db = TestDb::new("tools-get-job-retry");
    JobRow { status: "lost", ..JobRow::new("lost") }.insert(&db.conn);
    JobRow { status: "queued", ..JobRow::new("retry") }.insert(&db.conn);
    JobRow::new("plain").insert(&db.conn);
    db.conn.execute("UPDATE jobs SET retry_of_job_id = 'lost', auto_retry = 1 WHERE id = 'retry'", []).unwrap();

    let links = |id: &str| {
        let v = get_job(&db.conn, id).unwrap();
        (v.retry_of, v.retried_as)
    };
    assert_eq!(links("lost"), (None, Some("retry".to_string())), "[ctl:retried_as]");
    assert_eq!(links("retry"), (Some("lost".to_string()), None));
    assert_eq!(links("plain"), (None, None));
    let json = json_of(&get_job(&db.conn, "plain").unwrap());
    assert!(json.contains("\"retry_of\":null") && json.contains("\"retried_as\":null"), "both keys always present: {json}");

    db.conn.execute("DELETE FROM jobs WHERE id = 'lost'", []).unwrap();
    assert_eq!(links("retry"), (None, None), "[ctl:retry_of_gone] the original is gone: null, not its stale id");
    JobRow { status: "lost", ..JobRow::new("lost2") }.insert(&db.conn);
    JobRow { status: "queued", ..JobRow::new("retry2") }.insert(&db.conn);
    db.conn.execute("UPDATE jobs SET retry_of_job_id = 'lost2', auto_retry = 1 WHERE id = 'retry2'", []).unwrap();
    db.conn.execute("DELETE FROM jobs WHERE id = 'retry2'", []).unwrap();
    assert_eq!(links("lost2"), (None, None), "the retry is gone: null");
}

/// The largest `get_job` still fits with both links at their largest (36-character ids). A
/// measurement, not a guard: the view has about 18 KB of headroom (see the lineage cap test).
#[test]
fn the_largest_get_job_with_retry_links_fits_under_the_cap() {
    let db = TestDb::new("tools-get-job-big-retry");
    largest_get_job(&db.conn, "big");
    let (of, as_) = (super::test_support::id36("original"), super::test_support::id36("retry"));
    JobRow::new(&of).insert(&db.conn);
    JobRow::new(&as_).insert(&db.conn);
    db.conn.execute("UPDATE jobs SET retry_of_job_id = ?1, auto_retry = 1 WHERE id = 'big'", [&of]).unwrap();
    db.conn.execute("UPDATE jobs SET retry_of_job_id = 'big', auto_retry = 1 WHERE id = ?1", [&as_]).unwrap();
    let view = get_job(&db.conn, "big").expect("the largest get_job is served");
    assert_eq!((view.retry_of.as_deref(), view.retried_as.as_deref()), (Some(of.as_str()), Some(as_.as_str())));
    assert_fits(&view, "the largest get_job with both links fits");
    eprintln!("retry links get_job: {} bytes (cap 40000)", super::test_support::size_of(&view));
}
