//! The fifteen read tools end to end (ADR-027 M2b Part B; the W1-M amendment's four; ADR-032's `get_profile`): registered in the `rmcp` service, served on
//! `tauri::async_runtime` over the real socket, and read by a raw NDJSON client, so every assertion
//! is on what the model would receive. The database is a scratch one seeded with the Part A
//! fixtures (`tools::test_support`); the service reaches it through a recording `DbSource`.

use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::lifecycle::{Hooks, LifecycleEnv, McpLifecycle};
use super::listener::{kernel_peer_uid, own_uid};
use super::read_tools::{error_text, output_request, respond, served_text, ReadOutputArgs, COMPARE_GEOMETRY, GET_GEOMETRY, GET_JOB, LIST_JOBS, MEASURE};
use super::service::{bounded_error_text, ConnState, HostPaths, ARGUMENT_ERROR_PREFIX, BUSY, RECOVERY_SENTENCE};
use super::test_support::{eventually, no_write_seams, tool_text, Client, Ran, RecordingDb, Scratch};
use super::REQUESTS_PER_CONNECTION;
use crate::commands::settings::DbState;
use crate::mcp::steps::reconcile_submitting_conn;
use crate::mcp::test_db::TestDb;
use crate::mcp::tools::output::OutputRequest;
use crate::mcp::tools::test_support::{
    grid_molecule, index_manual, largest_get_job, largest_groups, largest_list_jobs, largest_manual, largest_profiles,
    largest_search_lines, largest_tail_lines, molecule, output_job, results_json, store_results, unitless_numeric_keys, JobRow,
    WATER_COORDS, WATER_INPUT,
};
use crate::mcp::tools::compare_tests::six_hundred_atoms;
use crate::mcp::tools::goat_tests::{dir as goat_dir, read as goat_read, synthetic as goat_synthetic};
use crate::mcp::tools::profile_tests::{pair_args, research_shape_at_the_limits, seed_pair};
use crate::mcp::tools::test_support::id36;
use crate::mcp::tools::mode_tests::{saddle_frequencies, saddle_geometry, SADDLE_HESS};
use crate::mcp::tools::{ToolError, ECHO_MAX_BYTES, REFUSAL_MAX_BYTES, RESULT_CAP_BYTES};

const SOON: Duration = Duration::from_secs(5);

/// The B7 amendment's organization writes (`organize_tools`), listed beside the reads.
const ORGANIZE_TOOLS: [&str; 3] = ["move_jobs", "rename_group", "move_group"];

/// The fifteen read tools of decision 7, the W1-M amendment and ADR-032 (with `get_grant` and
/// `wait_for_jobs`, the seventeen reads of `TOOL_KINDS`).
const READ_TOOLS: [&str; 15] = [
    "list_jobs",
    "get_job",
    "get_results",
    "get_geometry",
    "measure",
    "read_output",
    "search_manual",
    "list_run_targets",
    "memory_estimate",
    "list_groups",
    "compare_geometry",
    "get_mode",
    "list_molecules",
    "get_goat_ensemble",
    "get_profile",
];

const MEMINFO: &str = "MemTotal:       15988408 kB\nMemFree:         2683044 kB\nMemAvailable:    9000000 kB\n";
const WATER_XYZ: &str = "3\nwater\nO 0.0 0.0 0.117790\nH 0.0 0.755453 -0.471161\nH 0.0 -0.755453 -0.471161\n";

// ----- the served app -----

struct Served {
    /// The seeding connection and the data dir (`meminfo`, `jobs/`).
    db: TestDb,
    /// The service's own `DbState`, another connection on the same file.
    state: Arc<DbState>,
    recording: Arc<RecordingDb>,
    scratch: Scratch,
    lc: Arc<McpLifecycle>,
}

/// A served app over a fresh database (seeded by `seed` before the server starts).
fn served(tag: &str, seed: impl FnOnce(&TestDb)) -> Served {
    let db = TestDb::new(tag);
    std::fs::write(db.dir.join("meminfo"), MEMINFO).unwrap();
    seed(&db);
    let state = Arc::new(DbState(Mutex::new(db.open_another())));
    let recording = RecordingDb::new(state.clone());
    let scratch = Scratch::new(tag);
    let env = LifecycleEnv {
        paths: Ok(scratch.paths()),
        db: recording.clone(),
        host: Arc::new(HostPaths { meminfo: db.dir.join("meminfo"), data_dir: db.dir.clone() }),
        reconcile: Box::new(reconcile_submitting_conn),
        peer_uid: kernel_peer_uid(),
        own_uid: own_uid(),
        hooks: Hooks::default(),
        write_seams: no_write_seams(),
    };
    let lc = McpLifecycle::new(env);
    assert!(lc.set_enabled(true).unwrap().serving);
    recording.take();
    Served { db, state, recording, scratch, lc }
}

impl Served {
    fn client(&self) -> Client {
        let mut c = Client::connect(&self.scratch.paths().socket);
        c.initialize(1);
        c
    }

    fn live_connection(&self) -> Arc<ConnState> {
        let live = || self.lc.connections().into_iter().filter(|c| !c.is_closed()).collect::<Vec<_>>();
        assert!(eventually(SOON, || live().len() == 1));
        live().remove(0)
    }
}

/// A small world in which every tool has something to read.
fn small_world(db: &TestDb) {
    JobRow { input: WATER_INPUT, energy: Some(-76.4089), ..JobRow::new("w") }.insert(&db.conn);
    JobRow::new("r").insert(&db.conn);
    store_results(&db.conn, "r", &results_json(3, 2, 1, 1, "Å"));
    molecule(&db.conn, "water", WATER_XYZ, 0, 1);
    output_job(&db.conn, &db.dir, "o", (0..5).map(|i| format!("line {i}")));
    index_manual(&db.conn, &[("contents/RI".into(), "RIJCOSX".into(), vec!["Essential".into()], "The RIJCOSX approximation.".into())]);
    db.conn.execute("INSERT INTO groups (id, name) VALUES ('g', 'study')", []).unwrap();
    store_saddle(db, "m", SADDLE_INPUT);
    goat_fixture_job(db, "goat", "c6a2c1b4");
    seed_pair(&db.conn, &db.dir);
}

/// An input whose `!` line is a plain OptTS + Freq (inside the measured `.hess` frame).
const SADDLE_INPUT: &str = "! r2SCAN-3c OptTS Freq\n* xyz 0 1\nH 0 0 0\n*\n";

/// Job `id`: the real saddle (19 atoms, mode 6 imaginary) as `parse_and_store` stores it — the
/// verified `.hess` frequencies and the final geometry — with `input.hess` in its directory.
fn store_saddle(db: &TestDb, id: &str, input: &str) {
    let dir = db.dir.join("jobs").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("input.hess"), SADDLE_HESS).unwrap();
    JobRow { input, job_dir: dir.to_str(), ..JobRow::new(id) }.insert(&db.conn);
    let mut v = results_json(0, 0, 0, 0, "Å");
    v["frequencies"] = serde_json::to_value(saddle_frequencies()).unwrap();
    v["final_geometry"] = serde_json::to_value(saddle_geometry()).unwrap();
    v["scan"] = Value::Null;
    v["neb"] = Value::Null;
    store_results(&db.conn, id, &v);
}

/// Job `id`: a finished GOAT job whose directory is the real fixture `tests/fixtures/goat/<id8>/`
/// (read only).
fn goat_fixture_job(db: &TestDb, id: &str, id8: &str) {
    let dir = goat_dir(id8);
    let input = goat_read(id8, "input.inp");
    JobRow { input: &input, status: "completed", job_dir: dir.to_str(), ..JobRow::new(id) }.insert(&db.conn);
}

/// One valid call of each tool on [`small_world`].
fn small_calls() -> Vec<(&'static str, Value)> {
    vec![
        ("list_jobs", json!({})),
        ("get_job", json!({ "job_id": "w" })),
        ("get_results", json!({ "job_id": "r" })),
        ("get_geometry", json!({ "source": "molecule:water" })),
        ("measure", json!({ "source": "molecule:water", "atom_indices": [1, 0, 2] })),
        ("read_output", json!({ "job_id": "o", "lines": 3 })),
        ("search_manual", json!({ "query": "RIJCOSX" })),
        ("list_run_targets", json!({})),
        ("memory_estimate", json!({ "header": "! wB97X-3c Opt\n", "target": "local" })),
        ("list_groups", json!({})),
        ("compare_geometry", json!({ "a": "molecule:water", "b": "molecule:water" })),
        ("get_mode", json!({ "source": "job:m", "mode_index": 6 })),
        ("list_molecules", json!({})),
        ("get_goat_ensemble", json!({ "job_id": "goat" })),
        ("get_profile", pair_args()),
    ]
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

/// Whether JSON `text` has whitespace outside its string literals (escapes inside strings honoured).
fn whitespace_outside_strings(text: &str) -> bool {
    let (mut in_string, mut escaped) = (false, false);
    for ch in text.chars() {
        if in_string {
            match (escaped, ch) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch.is_whitespace() {
            return true;
        }
    }
    false
}

#[test]
fn the_compactness_check_reads_strings() {
    assert!(!whitespace_outside_strings(r#"{"a":"x y\" z","b":[1,2]}"#));
    assert!(whitespace_outside_strings("{\"a\": 1}"));
    assert!(whitespace_outside_strings("{\n\"a\":1}"));
}

/// The longest run of `c` in `text`.
fn longest_run(text: &str, c: char) -> usize {
    text.split(|x| x != c).map(|run| run.chars().count()).max().unwrap_or(0)
}

// ----- registration -----

/// `tools/list` lists `get_grant` and exactly the fifteen read tools; each description carries the
/// recovery sentence, and the descriptions state what the brief requires. NEGATIVE CONTROLS: a tool
/// left out of the registration (`ctl:registered`) or a description without the sentence
/// (`ctl:recovery`) → red.
#[test]
fn the_read_tools_are_listed_with_the_recovery_sentence() {
    let s = served("rt-list", |_| {});
    let mut c = s.client();
    c.request(2, "tools/list", json!({}));
    let tools = c.response(2).unwrap()["result"]["tools"].as_array().unwrap().clone();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort();
    let mut expected: Vec<&str> =
        READ_TOOLS.iter().copied().chain(["get_grant", "create_job", "cancel_job", "create_group", "wait_for_jobs"]).chain(ORGANIZE_TOOLS).collect();
    expected.sort();
    assert_eq!(names, expected, "[ctl:registered]");

    let description = |name: &str| -> String {
        tools.iter().find(|t| t["name"] == name).unwrap()["description"].as_str().unwrap().to_string()
    };
    for name in READ_TOOLS {
        assert!(description(name).contains(RECOVERY_SENTENCE), "[ctl:recovery] {name}");
        assert!(description(name).len() < description_cap(name), "{name}: keep the description concise");
    }
    for name in ["measure", "get_geometry"] {
        assert!(description(name).contains("0-based"), "{name} says indices are 0-based");
    }
    let get_job = description("get_job");
    assert!(get_job.contains("rebuilt from the parsed input") && get_job.contains("values outside the display allowlist are not shown"));
    assert!(description("read_output").contains("bounded tail or search"));
    assert!(description("measure").contains("(Å)") && description("get_results").contains("(Eh)"));
    // The W1-M reads name their units, their caps and their refusals (ADR-027 W1-M amendment, item 8).
    let compare = description("compare_geometry");
    assert!(compare.contains("rmsd_ang") && compare.contains("Å") && compare.contains("at most 600") && compare.contains("0-based"));
    let mode = description("get_mode");
    assert!(mode.contains("frequency_cm1") && mode.contains("mass-weighted") && mode.contains("NEB or UseSym") && mode.contains("zero mode is refused"));
    let goat = description("get_goat_ensemble");
    assert!(goat.contains("energy_eh") && goat.contains("delta_e_kcal_mol") && goat.contains("298.15 K") && goat.contains("refused"));
    assert!(description("list_molecules").contains("reagents included") && description("list_molecules").contains("at most 80"));
    assert!(description("list_groups").contains("name_equals") && description("get_results").contains("imaginary_mode_indices"));
    assert!(description("memory_estimate").contains("profile name"));
    // ADR-032 §4: the profile's terms, units, limits and refusals.
    let profile = description("get_profile");
    assert!(profile.contains("dg_1atm_kcal") && profile.contains("RT ln V_m") && profile.contains("RT ln [S]") && profile.contains("(mol/L)"));
    assert!(profile.contains("2-40") && profile.contains("1-8") && profile.contains("count 1-4") && profile.contains("linear span"));
    assert!(profile.contains("298.15 K, 1 atm") && profile.contains("every refusal listed"));
    assert!(profile.contains("refused request|profile") && profile.contains("profile null") && profile.contains("point_indices"));
}

/// The per-tool description cap: 700 bytes, but the two job tools, which carry the target, lineage and
/// run-time meanings, keep 1,200 (`get_job`) and 1,100 (`list_jobs`) (ADR-024 o28 item 6, raised by the
/// ADR-027 M4d amendment, item 5, for the retarget clause; as `move_jobs` keeps 800).
fn description_cap(tool: &str) -> usize {
    match tool {
        "get_job" => 1_200,
        "list_jobs" => 1_100,
        _ => 700,
    }
}

/// The two job tools' caps, pinned (ADR-027 M4d amendment, item 5: 1,200 and 1,100). NEGATIVE CONTROL
/// (`ctl:desc_caps`): either cap moved in `description_cap` → red.
#[test]
fn the_job_tools_caps_are_the_amendments() {
    assert_eq!((description_cap("get_job"), description_cap("list_jobs")), (1_200, 1_100), "[ctl:desc_caps]");
}

/// `requested_target` now means where the draft will run, which Anton may change (ADR-027 M4d
/// amendment, item 5): both job descriptions say so inside the field's meaning, and point to the
/// `retarget` reason for the original. NEGATIVE CONTROL (`ctl:desc_retarget`): drop the clause from
/// `requested_target_meaning!` (or put a `). ` before it) → red.
#[test]
fn the_job_descriptions_say_anton_may_retarget() {
    for (name, description) in [("list_jobs", LIST_JOBS), ("get_job", GET_JOB)] {
        let requested = meaning(description, "requested_target");
        assert!(requested.contains("where it will run"), "[ctl:desc_retarget] {name}: {requested}");
        assert!(
            requested.contains("Claude's request unless Anton changed it") && requested.contains("a retarget reason then names the original"),
            "[ctl:desc_retarget] {name}: {requested}"
        );
    }
}

/// ADR-024 o28 item 6: both job descriptions carry the run-time sentence word for word, under their
/// caps, at the measured lengths (a wording change re-measures here). NEGATIVE CONTROLS
/// (`ctl:desc_run`): drop either sentence → red; `ctl:desc_cap`: the caps back to 900 → red.
#[test]
fn the_job_descriptions_say_what_the_run_times_are() {
    assert!(
        GET_JOB.contains(
            "run_started_at_utc / run_ended_at_utc / run_s are the job's real run, both ends on the clock named by \
             run_clock (laptop or server); never subtract them from any other time."
        ),
        "[ctl:desc_run] get_job: {GET_JOB}"
    );
    assert!(LIST_JOBS.contains("run_s: the real run time in seconds (start to exit on one clock)."), "[ctl:desc_run] list_jobs: {LIST_JOBS}");
    assert_eq!((GET_JOB.len(), LIST_JOBS.len()), (GET_JOB_LEN, LIST_JOBS_LEN), "the measured description lengths");
    assert!(GET_JOB.len() < description_cap("get_job") && LIST_JOBS.len() < description_cap("list_jobs"), "[ctl:desc_cap]");
}

/// ADR-024 o29 item 7: `get_job`'s description names the automatic-retry links and their null, word
/// for word (57 bytes with its trailing space), still under its cap (1,200 since the M4d amendment).
/// NEGATIVE CONTROL (`ctl:desc_retry`): drop the sentence → red (the text, and the measured length).
#[test]
fn get_job_describes_the_retry_links() {
    let sentence = "retry_of / retried_as: automatic-retry links, else null. ";
    assert_eq!(sentence.len(), 57);
    assert!(GET_JOB.contains(sentence), "[ctl:desc_retry] {GET_JOB}");
    assert_eq!(GET_JOB.len(), GET_JOB_LEN, "[ctl:desc_retry] the measured length");
    assert!(GET_JOB.len() < description_cap("get_job"));
}

/// ADR-029 §2a: `get_geometry`'s description lists the `irc:` forms, the `irc_end` fields and the sign
/// of `end_minus_ts`, word for word, under its cap, at the measured length; `measure` and
/// `compare_geometry` point to it for `irc_end`. NEGATIVE CONTROL (`ctl:desc_geom_irc`): replace the
/// sign clause with a same-length filler → the length pin stays green and the says-loop is red.
#[test]
fn get_geometry_describes_the_irc_ends_and_their_sign() {
    for says in [
        "job:<id>/goat:<k>, job:<id>/irc:F|B|TS or molecule:<id>",
        "An irc:F|B end adds irc_end: end, verdict, frames, end_minus_ts_eh and _kcal_mol",
        "(end_minus_ts < 0 means the end lies below the TS)",
        "max_ and rms_grad_eh_per_bohr, or detail_absent saying why they are missing.",
    ] {
        assert!(GET_GEOMETRY.contains(says), "[ctl:desc_geom_irc] get_geometry says `{says}`: {GET_GEOMETRY}");
    }
    assert!(MEASURE.contains("source and irc_end as in get_geometry."), "{MEASURE}");
    assert!(COMPARE_GEOMETRY.contains("(sources, and a_/b_irc_end, as in get_geometry)"), "{COMPARE_GEOMETRY}");
    assert_eq!(
        (GET_GEOMETRY.len(), MEASURE.len(), COMPARE_GEOMETRY.len()),
        (GET_GEOMETRY_LEN, MEASURE_LEN, COMPARE_GEOMETRY_LEN),
        "the measured description lengths"
    );
    for (name, d) in [("get_geometry", GET_GEOMETRY), ("measure", MEASURE), ("compare_geometry", COMPARE_GEOMETRY)] {
        assert!(d.contains(RECOVERY_SENTENCE) && d.len() < description_cap(name), "{name}: {} bytes", d.len());
    }
}

/// The measured lengths of the three geometry reads' descriptions, bytes, with the 55-byte recovery
/// sentence (ADR-029 G1d: 398 → 629, 454 → 466, 612 → 631, each of `< 700`).
const GET_GEOMETRY_LEN: usize = 629;
const MEASURE_LEN: usize = 466;
const COMPARE_GEOMETRY_LEN: usize = 631;

/// The measured description lengths, bytes, with the 55-byte recovery sentence (ADR-027 B13
/// amendment, item 8) and the 75-byte retarget clause (M4d amendment, item 5: 1,095 → 1,170 of
/// `< 1,200`, 939 → 1,014 of `< 1,100`).
const GET_JOB_LEN: usize = 1_170;
const LIST_JOBS_LEN: usize = 1_014;

/// The sentence of `description` that defines `field` (from `field:` to the first `). ` after it).
fn meaning<'a>(description: &'a str, field: &str) -> &'a str {
    let label = format!("{field}:");
    let Some(start) = description.find(&label) else { return "" };
    let rest = &description[start..];
    &rest[..rest.find("). ").map_or(rest.len(), |i| i + 1)]
}

/// ADR-027 M4c amendment, item 5: what the client reads is the tool descriptions, so both job tools'
/// descriptions name `requested_target` and give both null meanings: `target_profile_id` null is
/// "not submitted" as well as "this machine", and `requested_target` null is a job Claude did not
/// create **or** one created before targets were stored (which cannot be run). Both stay under the
/// per-tool description cap. NEGATIVE CONTROLS: `ctl:desc_names` — drop `requested_target_meaning!()`
/// from either description; `ctl:desc_not_submitted` — drop "not submitted, or " from
/// `target_profile_id_meaning!`; `ctl:desc_legacy` — drop the "or one created before targets were
/// stored" clause from `requested_target_meaning!` → red.
#[test]
fn the_job_descriptions_say_what_each_null_target_means() {
    for (name, description) in [("list_jobs", LIST_JOBS), ("get_job", GET_JOB)] {
        assert!(description.contains("requested_target:"), "[ctl:desc_names] {name} names requested_target: {description}");
        let profile = meaning(description, "target_profile_id");
        assert!(profile.contains("this machine"), "{name}: {profile}");
        assert!(profile.contains("not submitted"), "[ctl:desc_not_submitted] {name}: {profile}");
        let requested = meaning(description, "requested_target");
        assert!(requested.contains("`local` or a profile id"), "{name}: {requested}");
        assert!(requested.contains("did not create"), "{name}: {requested}");
        assert!(
            requested.contains("created before targets were stored") && requested.contains("cannot be run"),
            "[ctl:desc_legacy] {name}: {requested}"
        );
        assert!(description.contains(RECOVERY_SENTENCE) && description.len() < description_cap(name), "{name}: {} bytes", description.len());
        // ADR-031 L5 / ADR-027 amendment 2: the lineage fields and their null meanings.
        // `ctl:desc_lineage` — drop `lineage_meaning!()` from either description → red.
        assert!(
            description.contains("source_ref:") && description.contains("source_note: why a claimed source was not recorded"),
            "[ctl:desc_lineage] {name}: {description}"
        );
        // `ctl:desc_cut` — drop the `$cut` sentence from either description → red.
        let cut = if name == "list_jobs" { "may be cut, ending in …; get_job gives the full ref" } else { "source_ref is given in full" };
        assert!(description.contains(cut), "[ctl:desc_cut] {name}: {description}");
    }
    assert!(GET_JOB.contains("rebuilt from the parsed input") && GET_JOB.contains("values outside the display allowlist are not shown"));
    // The coordinate block is never returned: Claude reads this sentence, not the code (ADR-027 decision
    // 7's table makes it bold). `ctl:desc_no_coordinates` — drop "never the coordinate block" → red.
    assert!(GET_JOB.contains("never the coordinate block"), "[ctl:desc_no_coordinates] {GET_JOB}");
}

/// Every read tool's input schema refuses unknown properties, and an unknown argument is a tool
/// error, never ignored. NEGATIVE CONTROL (`ctl:deny_unknown`): `list_jobs`' arguments without
/// `deny_unknown_fields` → red.
#[test]
fn unknown_arguments_are_refused() {
    let s = served("rt-unknown", small_world);
    let mut c = s.client();
    c.request(2, "tools/list", json!({}));
    let tools = c.response(2).unwrap()["result"]["tools"].as_array().unwrap().clone();
    for name in READ_TOOLS {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["additionalProperties"], json!(false), "[ctl:deny_unknown] {name}: {}", tool["inputSchema"]);
    }
    for (i, (name, mut args)) in small_calls().into_iter().enumerate() {
        args["no_such_argument"] = json!(1);
        let (text, is_error) = c.call_and_wait(100 + i as u64, name, args);
        assert!(is_error && text.contains("unknown field `no_such_argument`"), "[ctl:deny_unknown] {name}: {text}");
    }
}

/// The schema carries the cores' bounds.
#[test]
fn the_schemas_bound_strings_and_integers() {
    let s = served("rt-schema", |_| {});
    let mut c = s.client();
    c.request(2, "tools/list", json!({}));
    let tools = c.response(2).unwrap()["result"]["tools"].as_array().unwrap().clone();
    let prop = |tool: &str, p: &str| tools.iter().find(|t| t["name"] == tool).unwrap()["inputSchema"]["properties"][p].clone();
    assert_eq!(prop("list_jobs", "limit")["maximum"], json!(40));
    assert_eq!((prop("measure", "atom_indices")["minItems"].clone(), prop("measure", "atom_indices")["maxItems"].clone()), (json!(2), json!(4)));
    assert_eq!(prop("read_output", "query")["maxLength"], json!(200));
    assert_eq!(prop("read_output", "lines")["maximum"], json!(400));
    assert_eq!(prop("search_manual", "query")["maxLength"], json!(500));
    assert_eq!(prop("memory_estimate", "header")["maxLength"], json!(20000));
    assert_eq!(prop("list_groups", "limit")["maximum"], json!(50));
    assert_eq!((prop("list_groups", "project")["minLength"].clone(), prop("list_groups", "project")["maxLength"].clone()), (json!(1), json!(64)));
    assert_eq!(prop("list_groups", "path_contains")["maxLength"], json!(200));
    assert_eq!(prop("list_groups", "name_equals")["maxLength"], json!(200));
    assert_eq!(prop("compare_geometry", "atoms")["maxItems"], json!(600));
    assert_eq!(prop("get_mode", "groups")["maxItems"], json!(20));
    assert_eq!(prop("list_molecules", "limit")["maximum"], json!(80));
    assert_eq!(prop("get_goat_ensemble", "limit")["maximum"], json!(200));
    assert_eq!((prop("get_profile", "points")["minItems"].clone(), prop("get_profile", "points")["maxItems"].clone()), (json!(2), json!(40)));
    assert_eq!(prop("get_profile", "solvent_concentration_m")["maximum"], json!(60.0));
}

// ----- size, as the client receives it -----

/// The largest realistic result of every tool (the Part A fixtures that drive each core to its cap),
/// read through the socket, is at most 40,000 UTF-8 bytes and says that it cut or paged; a geometry
/// above 600 atoms comes back as a bounded tool error.
#[test]
fn the_largest_result_of_every_tool_fits_as_the_client_receives_it() {
    let mut profile_args = Value::Null;
    let s = served("rt-largest", |db| {
        largest_get_job(&db.conn, "big");
        largest_list_jobs(&db.conn);
        JobRow::new("res").insert(&db.conn);
        store_results(&db.conn, "res", &results_json(5_000, 5_000, 3_000, 100, "Å"));
        grid_molecule(&db.conn, "at", 600);
        grid_molecule(&db.conn, "over", 601);
        output_job(&db.conn, &db.dir, "wide", largest_tail_lines());
        output_job(&db.conn, &db.dir, "hits", largest_search_lines());
        largest_manual(&db.conn);
        largest_profiles(&db.conn);
        largest_groups(&db.conn);
        largest_w1m(db);
        profile_args = research_shape_at_the_limits().seed(&db.conn, &db.dir);
    });
    let mut c = s.client();
    let calls: Vec<(&str, Value, &str)> = vec![
        ("list_jobs", json!({ "limit": 40 }), "/jobs/39/title_truncated"),
        ("get_job", json!({ "job_id": "big" }), "/header_truncated"),
        ("get_results", json!({ "job_id": "res" }), "/scan/points_truncated"),
        ("get_geometry", json!({ "source": "molecule:at" }), ""),
        ("measure", json!({ "source": "molecule:over", "atom_indices": [0, 300, 600] }), ""),
        ("read_output", json!({ "job_id": "wide", "lines": 400 }), "/truncated"),
        ("read_output", json!({ "job_id": "hits", "query": "HIT", "context_lines": 3, "limit": 50 }), ""),
        ("search_manual", json!({ "query": "basis", "limit": 20 }), "/more_may_exist"),
        ("list_run_targets", json!({}), "/profiles_truncated"),
        ("memory_estimate", json!({ "header": "! wB97X-3c CPCM(DMF) Opt Freq\n%pal nprocs 8 end\n", "target": "local" }), ""),
        ("list_groups", json!({ "limit": 100 }), "/groups/49/path_truncated"),
        ("compare_geometry", json!({ "a": format!("molecule:{}", id36("cmp-a")), "b": format!("molecule:{}", id36("cmp-b")) }), ""),
        (
            "get_mode",
            json!({ "source": format!("job:{}", id36("mode150")), "mode_index": 6, "include_vector": true,
                    "groups": (0..20).map(|g| (g * 7..g * 7 + 7).collect::<Vec<usize>>()).collect::<Vec<_>>(),
                    "compare_to": { "source": format!("job:{}", id36("mode150")), "mode_index": 6 } }),
            "",
        ),
        ("list_molecules", json!({ "limit": 80 }), "/molecules/0/name_truncated"),
        ("get_goat_ensemble", json!({ "job_id": id36("goat240") }), "/method_level_truncated"),
        ("get_profile", profile_args, "/jobs/41/title_truncated"),
    ];
    let mut seen: Vec<&str> = Vec::new();
    for (i, (name, args, flag)) in calls.into_iter().enumerate() {
        let (text, is_error) = c.call_and_wait(10 + i as u64, name, args);
        assert!(!is_error, "{name}: {text}");
        assert!(text.len() <= RESULT_CAP_BYTES, "{name}: {} bytes reach the client", text.len());
        if !flag.is_empty() {
            assert_eq!(json_of(&text).pointer(flag), Some(&json!(true)), "{name}: {flag} reaches the client");
        }
        seen.push(name);
    }
    seen.dedup();
    assert_eq!(seen, READ_TOOLS);
    let next = json_of(&c.call_and_wait(40, "list_groups", json!({ "limit": 100 })).0);
    assert_eq!((next["limit"].clone(), next["next_offset"].clone()), (json!(50), json!(50)), "the page says it was clamped and where the next one starts");

    let (refused, is_error) = c.call_and_wait(41, "get_geometry", json!({ "source": "molecule:over" }));
    assert!(is_error && refused.contains("601 atoms") && refused.contains("measure"), "{refused}");
    assert!(refused.len() <= REFUSAL_MAX_BYTES);
}

/// The W1-M reads at their caps, with 36-character ids as the app mints them: the four compare lists
/// full at 600 atoms, a 150-atom mode (the vector, 20 groups and a `compare_to`), 100 molecules with
/// escape-heavy names (80 a page), and a 240-member ensemble (200 a page) with a long method level.
fn largest_w1m(db: &TestDb) {
    let xyz = |atoms: &[crate::mcp::classify::SourceAtom]| -> String {
        let mut t = format!("{}\ncompare\n", atoms.len());
        for a in atoms {
            t.push_str(&format!("{} {:.8} {:.8} {:.8}\n", a.element, a.x_ang, a.y_ang, a.z_ang));
        }
        t
    };
    let (a, b) = six_hundred_atoms();
    molecule(&db.conn, &id36("cmp-a"), &xyz(&a), 0, 1);
    molecule(&db.conn, &id36("cmp-b"), &xyz(&b), 0, 1);

    // A 150-atom job with two orthogonal vibrational modes, its `.hess` masses in its directory.
    let atoms = 150;
    let n = 3 * atoms;
    let raw: Vec<f64> = (0..n).map(|r| if r % 2 == 0 { 1.0 } else { -1.0 } * (0.5 + ((r * 7919) % 1000) as f64 / 1000.0)).collect();
    let norm = raw.iter().map(|x| x * x).sum::<f64>().sqrt();
    let u: Vec<f64> = raw.iter().map(|x| x / norm).collect();
    let mut w: Vec<f64> = (0..n).map(|r| if r == 0 { 1.0 } else { 0.0 }).collect();
    for r in 0..n {
        w[r] -= u[0] * u[r];
    }
    let wn = w.iter().map(|x| x * x).sum::<f64>().sqrt();
    let mut modes = vec![0.0; n * n];
    for r in 0..n {
        modes[r * n + 6] = u[r];
        modes[r * n + 7] = w[r] / wn;
    }
    let mut freqs = vec![0.0; n];
    freqs[6] = -1234.567891;
    freqs[7] = 345.678912;
    let geometry: Vec<[f64; 3]> = (0..atoms).map(|i| [(i % 10) as f64 * 1.537, ((i / 10) % 5) as f64 * 1.541, (i / 50) as f64 * 1.529]).collect();
    let id = id36("mode150");
    let dir = db.dir.join("jobs").join(&id);
    std::fs::create_dir_all(&dir).unwrap();
    let mut hess = format!("$atoms\n{atoms}\n");
    for p in &geometry {
        hess.push_str(&format!(" C     12.01100     {:.6} {:.6} {:.6}\n", p[0] * 1.8897, p[1] * 1.8897, p[2] * 1.8897));
    }
    std::fs::write(dir.join("input.hess"), hess).unwrap();
    JobRow { input: SADDLE_INPUT, job_dir: dir.to_str(), ..JobRow::new(&id) }.insert(&db.conn);
    let mut v = results_json(0, 0, 0, 0, "Å");
    v["frequencies"] = json!({
        "elements": vec!["C"; atoms], "frequencies_cm": freqs, "imaginary_count": 1, "zero_count": 6, "is_linear": false,
        "ir_intensity_km_mol": vec![0.0; n], "n_modes": n, "normal_modes": modes, "temperature_k": null, "scale_factor": null,
        "unknown_sections": []
    });
    v["final_geometry"] = json!({ "elements": vec!["C"; atoms], "xyz_angstrom": geometry });
    v["scan"] = Value::Null;
    v["neb"] = Value::Null;
    store_results(&db.conn, &id, &v);

    let mut big = String::from("200\nbig\n");
    let elements = ["C", "H", "N", "O", "F", "P", "S", "Cl", "Br", "Si", "B", "Se", "Na", "K", "Li", "Mg"];
    for i in 0..200 {
        big.push_str(&format!("{} {} 0 0\n", elements[i % elements.len()], i as f64 * 1.5));
    }
    for i in 0..100 {
        db.conn
            .execute(
                "INSERT INTO molecules (id, name, xyz, is_reagent, created_at) VALUES (?1, ?2, ?3, 1, '2099-01-01 00:00:00')",
                rusqlite::params![id36(&format!("mol{i}")), "\"\\\u{1}".repeat(400), big],
            )
            .unwrap();
    }

    let (ens, out) = goat_synthetic(240);
    let id = id36("goat240");
    let dir = db.dir.join("jobs").join(&id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("input.finalensemble.xyz"), ens).unwrap();
    std::fs::write(dir.join("output.out"), out).unwrap();
    let input = format!("! XTB GOAT ALPB(DMF) {}\n* xyz 0 1\nC 0 0 0\n*\n", "TightOpt ".repeat(20));
    JobRow { input: &input, status: "completed", job_dir: dir.to_str(), ..JobRow::new(&id) }.insert(&db.conn);
}

// ----- the coordinate guard, as the client receives it -----

const ECHO_ROW: &str = "4.10220628";

/// A failed job whose title is a coordinate row and whose error ends in ORCA's echo of an input row:
/// `get_job` and `list_jobs` withhold exactly those fields, name them, and serve the rest; no
/// coordinate reaches the client. NEGATIVE CONTROL (`ctl:withheld_dropped`): the mapping drops
/// `withheld_fields` → red.
#[test]
fn get_job_and_list_jobs_withhold_coordinate_rows_end_to_end() {
    let error = format!("ORCA finished by error termination in SCF\n|  6> C     {ECHO_ROW}   -0.56008055    0.58413357\n");
    let s = served("rt-withheld", |db| {
        JobRow { title: "O 0.000000 0.000000 0.117790", input: WATER_INPUT, status: "failed", error: Some(&error), ..JobRow::new("leak") }
            .insert(&db.conn);
    });
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(2, "get_job", json!({ "job_id": "leak" }));
    assert!(!is_error, "{text}");
    let view = json_of(&text);
    assert_eq!(view["withheld_fields"], json!(["title", "error"]), "[ctl:withheld_dropped] {text}");
    let header = view["header"].as_str().unwrap_or_default();
    assert!(header.starts_with("! B3LYP def2-SVP Opt\n%maxcore 2000") && header.contains("nprocs 4"), "the rest is served: {header}");
    assert_eq!(view["atom_count"], json!(3));
    for secret in WATER_COORDS.iter().chain([&ECHO_ROW]) {
        assert!(!text.contains(secret), "get_job carries {secret}: {text}");
    }

    let (text, is_error) = c.call_and_wait(3, "list_jobs", json!({}));
    assert!(!is_error, "{text}");
    let row = &json_of(&text)["jobs"][0];
    assert_eq!(row["withheld_fields"], json!(["title", "error_excerpt"]), "[ctl:withheld_dropped] {text}");
    for secret in WATER_COORDS.iter().chain([&ECHO_ROW]) {
        assert!(!text.contains(secret), "list_jobs carries {secret}: {text}");
    }
}

/// An input with a `%coords` block and a second job reaches the client as markers only.
#[test]
fn geometry_constructs_reach_the_client_as_markers_only() {
    let coords = format!("! SP\n%coords\n Coords\n  H 0.000000 0.755453 -0.471161\n end\nend\n{}", &WATER_INPUT[WATER_INPUT.find("* xyz").unwrap()..]);
    let second = format!("{WATER_INPUT}\n$new_job\n! B3LYP def2-SVP SP\n* xyz 0 1\nO 0.000000 0.000000 0.117790\n*\n");
    let s = served("rt-markers", |db| {
        JobRow { input: &coords, ..JobRow::new("coords") }.insert(&db.conn);
        JobRow { input: &second, ..JobRow::new("second") }.insert(&db.conn);
    });
    let mut c = s.client();
    for (i, (id, marker)) in [("coords", "# a geometry block (%coords) at line 2, not shown"), ("second", "# a second job at line 10, not shown")]
        .into_iter()
        .enumerate()
    {
        let (text, is_error) = c.call_and_wait(2 + i as u64, "get_job", json!({ "job_id": id }));
        assert!(!is_error, "{text}");
        let header = json_of(&text)["header"].as_str().unwrap_or_default().to_string();
        assert!(header.contains(marker), "{id}: {header}");
        for secret in WATER_COORDS {
            assert!(!text.contains(secret), "{id} carries {secret}: {text}");
        }
    }
}

// ----- error mapping -----

/// A refusal for an oversized or malicious input comes back bounded: at most 600 bytes, quoting at
/// most 200 bytes of the input, never a job's source text. Covers a core refusal (an unknown id), a
/// reused reader's refusal (the resolver), `rmcp`'s argument errors (an unknown field's name, a
/// string for a number) and an input refused for its length. NEGATIVE CONTROLS
/// (`ctl:error_quotes_input`): the `get_job` error quotes the id it was given; the source reference's
/// length bound removed (`ctl:source_bound`, the resolver quotes it) → red.
#[test]
fn a_refusal_quotes_at_most_an_echo_of_the_input() {
    let s = served("rt-refusal", |db| {
        JobRow { input: WATER_INPUT, status: "failed", ..JobRow::new("failed") }.insert(&db.conn);
        output_job(&db.conn, &db.dir, "out", (0..3).map(|i| format!("line {i}")));
    });
    let mut c = s.client();
    let a = "A".repeat(100_000);
    let mut unknown = json!({});
    unknown["B".repeat(10_000)] = json!(1);
    // `get_profile`'s argument error stays a tool error: an unknown 10,000-byte field.
    let mut profile_unknown = pair_args();
    profile_unknown["G".repeat(10_000)] = json!(1);
    let cases: Vec<(&str, Value, char)> = vec![
        ("get_job", json!({ "job_id": a }), 'A'),
        ("get_geometry", json!({ "source": format!("job:{a}") }), 'A'),
        ("measure", json!({ "source": format!("molecule:{a}"), "atom_indices": [0, 1] }), 'A'),
        ("list_jobs", unknown, 'B'),
        ("list_groups", json!({ "limit": "C".repeat(10_000) }), 'C'),
        ("read_output", json!({ "job_id": "out", "query": "D".repeat(10_000) }), 'D'),
        ("memory_estimate", json!({ "header": "E".repeat(30_000), "target": "local" }), 'E'),
        ("search_manual", json!({ "query": "F".repeat(1_000) }), 'F'),
        ("get_profile", profile_unknown, 'G'),
    ];
    for (i, (name, args, c_in)) in cases.into_iter().enumerate() {
        let (text, is_error) = c.call_and_wait(10 + i as u64, name, args);
        assert!(is_error, "[ctl:error_quotes_input] {name}: refused, not served: {}", &text[..text.len().min(300)]);
        assert!(text.len() <= REFUSAL_MAX_BYTES, "[ctl:error_quotes_input] {name}: {} bytes", text.len());
        assert!(longest_run(&text, c_in) <= ECHO_MAX_BYTES, "[ctl:error_quotes_input] {name}: {} bytes of input quoted", longest_run(&text, c_in));
    }
    // A job without a geometry: the refusal names the source, never the job's input.
    let (text, is_error) = c.call_and_wait(30, "get_geometry", json!({ "source": "job:failed" }));
    assert!(is_error && text.contains("without success"), "{text}");
    for secret in WATER_COORDS {
        assert!(!text.contains(secret), "{text}");
    }
}

/// A refused profile is an ordinary **result**, not a tool error, and lists every refusal — ten
/// here, far over the 600 bytes a tool error keeps — each entry present as the client receives it.
/// NEGATIVE CONTROL (`ctl:refusal_list_whole`): the list cut back to 600 bytes, or served as a tool
/// error → red.
#[test]
fn a_refused_profile_is_a_result_listing_every_refusal() {
    let s = served("rt-profile-refusals", |db| {
        seed_pair(&db.conn, &db.dir);
        db.conn.execute("UPDATE results SET imaginary_count = NULL, free_energy_g_eh = NULL", []).unwrap();
        db.conn.execute("UPDATE jobs SET status = 'completed' WHERE id IN ('pa', 'pts', 'ph2')", []).unwrap();
    });
    let mut c = s.client();
    let mut args = pair_args();
    args["points"][1]["members"].as_array_mut().unwrap().push(json!({ "job_id": "ghost", "role": "solute" }));
    let (text, is_error) = c.call_and_wait(2, "get_profile", args);
    assert!(!is_error, "[ctl:refusal_list_whole] a refusal is a result: {}", &text[..text.len().min(300)]);
    assert!(text.len() > REFUSAL_MAX_BYTES, "[ctl:refusal_list_whole] {} bytes: {text}", text.len());
    let v = json_of(&text);
    assert_eq!((v["refused"].clone(), v["profile"].clone()), (json!("profile"), Value::Null));
    assert!(v.get("points").is_none() && v.get("span").is_none(), "no profile number in a refusal");
    let entries = v["refusals"].as_array().unwrap();
    assert_eq!((v["refusal_count"].clone(), entries.len(), v["refusals_truncated"].clone()), (json!(10), 10, json!(false)), "[ctl:refusal_list_whole] {text}");
    let has = |job: &str, problem: &str| entries.iter().any(|e| e["job_ids"] == json!([job]) && e["problem"] == json!(problem));
    for job in ["pa", "pts", "ph2"] {
        for problem in ["status completed, not `parsed`", "no stored G", "no stored imaginary-mode count"] {
            assert!(has(job, problem), "[ctl:refusal_list_whole] {job}: {problem}: {text}");
        }
    }
    assert!(has("ghost", "no such job, or its row was not read"), "[ctl:refusal_list_whole] {text}");
}

/// The over-long job id that used to be a tool error is a `refused: "request"` result that quotes
/// nothing of it (the longest run of the input in the result is 0); its position is named.
#[test]
fn an_over_long_profile_job_id_is_a_request_refusal_quoting_nothing() {
    let s = served("rt-profile-long-id", |_| {});
    let mut c = s.client();
    let args = json!({ "points": [{ "label": "a", "kind": "min", "members": [{ "job_id": "G".repeat(10_000), "role": "solute" }] },
                                  { "label": "b", "kind": "ts", "members": [{ "job_id": "out", "role": "solute" }] }] });
    let (text, is_error) = c.call_and_wait(2, "get_profile", args);
    assert!(!is_error, "{}", &text[..text.len().min(300)]);
    assert_eq!(longest_run(&text, 'G'), 0, "{text}");
    let v = json_of(&text);
    assert_eq!((v["refused"].clone(), v["profile"].clone(), v["refusal_count"].clone()), (json!("request"), Value::Null, json!(1)));
    assert_eq!(
        v["refusals"],
        json!([{ "point_indices": [0], "job_ids": [], "job_id_count": 0, "problem": "member 0: a job id is at most 200 bytes" }])
    );
}

/// The mapping's own size post-condition: a value over the cap is a tool error, never served (the
/// cores cap themselves, so only this test reaches it). NEGATIVE CONTROL (`ctl:service_cap`): the
/// check removed → red.
#[test]
fn the_mapping_refuses_a_result_over_the_cap() {
    let at_cap = "x".repeat(RESULT_CAP_BYTES - 2); // with its quotes, exactly the cap
    assert_eq!(served_text(&at_cap).unwrap().len(), RESULT_CAP_BYTES);
    let over = "x".repeat(RESULT_CAP_BYTES);
    let result = respond("list_jobs", Ok(over));
    assert_eq!(result.is_error, Some(true), "[ctl:service_cap] a result over the cap must not be served");
    let text = result.content[0].as_text().unwrap().text.clone();
    assert!(text.contains("over this tool's cap") && text.len() <= REFUSAL_MAX_BYTES, "[ctl:service_cap] {text}");
    let served = respond("list_jobs", Ok(at_cap));
    assert_eq!(served.is_error, Some(false));
}

/// Error text is the error's own message, bounded, whatever built it; `rmcp`'s argument error keeps
/// at most an echo of the input after its prefix. NEGATIVE CONTROLS: the mapping's cut dropped
/// (`ctl:error_clip`), or the argument error's echo cut dropped (`ctl:argument_echo`) → red.
#[test]
fn error_text_is_bounded_whatever_built_it() {
    let raw = ToolError::Refused("r".repeat(5_000)); // built without `ToolError::refused`
    assert!(error_text("get_job", &raw).len() <= REFUSAL_MAX_BYTES, "[ctl:error_clip]");
    let app = ToolError::App(crate::error::AppError::Internal("i".repeat(5_000)));
    let text = error_text("get_job", &app);
    assert!(text.starts_with("get_job failed: ") && text.len() <= REFUSAL_MAX_BYTES, "[ctl:error_clip] {text}");
    let argument = format!("{ARGUMENT_ERROR_PREFIX} unknown field `{}`, expected `job_id`", "x".repeat(5_000));
    let bounded = bounded_error_text(&argument);
    assert!(bounded.starts_with(ARGUMENT_ERROR_PREFIX) && longest_run(&bounded, 'x') <= ECHO_MAX_BYTES, "[ctl:argument_echo] {bounded}");
    assert_eq!(bounded_error_text("short"), "short");
}

/// `read_output` refuses an argument that does not belong to its mode rather than ignoring it.
#[test]
fn read_output_refuses_arguments_of_the_other_mode() {
    let args = |v: Value| -> ReadOutputArgs { serde_json::from_value(v).unwrap() };
    assert_eq!(output_request(&args(json!({ "job_id": "j" }))).unwrap(), OutputRequest::Tail { lines: None });
    assert!(matches!(output_request(&args(json!({ "job_id": "j", "limit": 5 }))), Err(ToolError::Refused(m)) if m.contains("limit")));
    assert!(matches!(output_request(&args(json!({ "job_id": "j", "query": "x", "lines": 5 }))), Err(ToolError::Refused(m)) if m.contains("lines")));
    let search = output_request(&args(json!({ "job_id": "j", "query": "SCF", "context_lines": 2 }))).unwrap();
    assert_eq!(
        search,
        OutputRequest::Search { query: "SCF".into(), regex: false, case_sensitive: false, context_lines: Some(2), offset: None, limit: None }
    );
}

// ----- threads and the lock -----

/// Every tool's database work runs on Tauri's blocking pool, never on an async worker. NEGATIVE
/// CONTROL (`ctl:db_on_async`): the shared `with_db` runs its read inline → red.
#[test]
fn database_work_runs_on_the_blocking_pool_never_an_async_worker() {
    let s = served("rt-threads", small_world);
    let mut c = s.client();
    for (i, (name, args)) in small_calls().into_iter().enumerate() {
        let (text, is_error) = c.call_and_wait(10 + i as u64, name, args);
        assert!(!is_error, "{name}: {text}");
        let touches = s.recording.take();
        assert!(!touches.is_empty(), "{name} reached the database");
        assert!(touches.iter().all(|t| t.ran == Ran::BlockingPool), "[ctl:db_on_async] {name}: {touches:?}");
    }
}

/// Every tool's answer reaches the client as `respond` writes it: compact JSON. A tool that built its
/// own reply (pretty JSON, no cap re-check) would skip the post-condition the size test relies on.
/// The observable: the served text has no whitespace outside its string literals (compact JSON).
/// Until W1-M this compared the text's length with its own re-serialisation; `get_mode`'s unrounded
/// shares broke that, because `serde_json` without `float_roundtrip` may parse a float one ulp off and
/// re-print it longer — a property of the parser, not of the reply. NEGATIVE CONTROL (`ctl:respond`):
/// `list_groups` replies with pretty JSON instead of `respond` → red.
#[test]
fn every_tool_answers_through_respond() {
    let s = served("rt-respond", small_world);
    let mut c = s.client();
    let mut seen: Vec<&str> = Vec::new();
    for (i, (name, args)) in small_calls().into_iter().enumerate() {
        let (text, is_error) = c.call_and_wait(10 + i as u64, name, args);
        assert!(!is_error, "{name}: {text}");
        let value = json_of(&text);
        assert!(value.as_object().is_some_and(|o| !o.is_empty()), "{name}: a non-empty object, so indentation would show: {text}");
        assert!(!whitespace_outside_strings(&text), "[ctl:respond] {name} is not served as compact JSON: {}", &text[..text.len().min(120)]);
        seen.push(name);
    }
    assert_eq!(seen, READ_TOOLS, "every read tool was checked");
}

/// `memory_estimate` runs with no lock taken by the service: its core locks `DbState` itself.
#[test]
fn memory_estimate_runs_without_the_lock() {
    let s = served("rt-memory", |_| {});
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(2, "memory_estimate", json!({ "header": "! wB97X-3c Opt\n", "target": "local" }));
    assert!(!is_error, "{text}");
    assert_eq!(json_of(&text)["target"], json!("local"));
    let touches = s.recording.take();
    assert!(!touches.is_empty() && touches.iter().all(|t| !t.lock_held && t.ran == Ran::BlockingPool), "{touches:?}");
}

fn mkfifo(path: &Path) {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path and a plain mode.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {}", path.display());
}

/// `read_output` reads `output.out` after the lock is released. The file is a FIFO, so the read
/// blocks in `open` until the test writes: while it is blocked (the call unanswered), `DbState` must
/// be free. NEGATIVE CONTROL (`ctl:lock_across_read`): the guard kept across the file read → red.
#[test]
fn read_output_reads_the_file_after_the_lock_is_released() {
    let s = served("rt-fifo", |db| {
        let dir = db.dir.join("jobs").join("pipe");
        std::fs::create_dir_all(&dir).unwrap();
        mkfifo(&dir.join("output.out"));
        JobRow { job_dir: dir.to_str(), ..JobRow::new("pipe") }.insert(&db.conn);
    });
    let fifo = s.db.dir.join("jobs").join("pipe").join("output.out");
    let mut c = s.client();
    c.call(2, "read_output", json!({ "job_id": "pipe" }));
    assert!(eventually(SOON, || !s.recording.take().is_empty()), "the call reached the database");
    // The path read takes microseconds; from here the call is blocked in `open` on the FIFO.
    std::thread::sleep(Duration::from_millis(300));
    let free_while_reading = eventually(Duration::from_secs(2), || s.state.0.try_lock().is_ok());
    c.set_read_timeout(Duration::from_millis(200));
    let unanswered = c.response(2).is_none();
    // Unblock the read: a writer opens (once the reader is in `open`) and closes.
    let opened = eventually(SOON, || std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo).is_ok());
    c.set_read_timeout(SOON);
    let reply = c.response(2);
    assert!(opened && unanswered, "the read was blocked on the FIFO (opened {opened}, unanswered {unanswered})");
    assert!(free_while_reading, "[ctl:lock_across_read] DbState was held while output.out was read");
    assert!(reply.is_some(), "the call ends once the FIFO is opened");
}

/// A fifth concurrent call of any read tool on one connection gets "busy, retry" at once: four
/// `list_jobs` calls hold the permits (blocked on `DbState`, which the test holds), and each tool's
/// fifth call is refused before the database is released. NEGATIVE CONTROL (`ctl:permit_skipped`):
/// `list_groups` takes no permit → red (its call waits on the database instead).
#[test]
fn a_fifth_concurrent_call_of_any_tool_is_refused_busy() {
    let s = served("rt-busy", small_world);
    let mut c = s.client();
    let conn = s.live_connection();
    let held = s.state.lock().unwrap();
    for id in 10..10 + REQUESTS_PER_CONNECTION as u64 {
        c.call(id, "list_jobs", json!({}));
    }
    assert!(eventually(SOON, || conn.in_flight() == REQUESTS_PER_CONNECTION), "four permits taken");
    c.set_read_timeout(Duration::from_secs(2));
    let mut refused = Vec::new();
    for (i, (name, args)) in small_calls().into_iter().enumerate() {
        c.call(100 + i as u64, name, args);
        let fifth = c.response(100 + i as u64).map(|r| tool_text(&r));
        refused.push((name, fifth == Some((BUSY.to_string(), true))));
    }
    drop(held);
    c.set_read_timeout(SOON);
    for id in 10..10 + REQUESTS_PER_CONNECTION as u64 {
        let (text, is_error) = tool_text(&c.response(id).unwrap());
        assert!(!is_error, "{text}");
    }
    let not_busy: Vec<&str> = refused.iter().filter(|(_, busy)| !busy).map(|(name, _)| *name).collect();
    assert!(not_busy.is_empty(), "[ctl:permit_skipped] a fifth call was not refused busy: {not_busy:?}");
    assert!(eventually(SOON, || conn.in_flight() == 0), "every permit returned");
}

// ----- the W1-M reads and changed rows, as the client receives them -----

/// `get_results` lists the imaginary modes' indices, zipped with their frequencies (the most negative
/// first), so `get_mode` is never given a guessed index. NEGATIVE CONTROL (`ctl:results_mode_indices`):
/// drop `imaginary_mode_indices` from `FrequencySummary` → red.
#[test]
fn get_results_lists_the_imaginary_mode_indices() {
    let s = served("rt-imag", |db| {
        small_world(db);
        JobRow::new("r3").insert(&db.conn);
        store_results(&db.conn, "r3", &results_json(0, 0, 3, 0, "Å"));
    });
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(2, "get_results", json!({ "job_id": "r3" }));
    assert!(!is_error, "{text}");
    let f = &json_of(&text)["frequencies"];
    assert_eq!(f["imaginary_mode_indices"], json!([2, 1, 0]), "[ctl:results_mode_indices] {f}");
    assert_eq!(f["imaginary_freqs_cm1"], json!([-102.0, -101.0, -100.0]));
    let (text, _) = c.call_and_wait(3, "get_results", json!({ "job_id": "m" }));
    assert_eq!(json_of(&text)["frequencies"]["imaginary_mode_indices"], json!([6]), "the saddle's imaginary mode");
}

/// `get_mode` end to end on the real saddle: the result walks clean with the vector (LOW-2: the
/// `displacement` key allowlisted, ADR item 8); `compare_to` the same job gives mass-weighted |cos| 1,
/// with the masses read from the job's `input.hess`; a job without `input.hess` and an NEB job are
/// refused by name. NEGATIVE CONTROL (`ctl:get_mode_hess`): `hess_masses` returning `Ok(None)` (no
/// `.hess` read) → the comparison is refused, red.
#[test]
fn get_mode_reads_the_hess_masses_and_refuses_by_name() {
    let s = served("rt-mode", |db| {
        small_world(db);
        store_saddle(db, "neb", "! r2SCAN-3c NEB-TS Freq\n* xyz 0 1\nH 0 0 0\n*\n");
        store_saddle(db, "nohess", SADDLE_INPUT);
        std::fs::remove_file(db.dir.join("jobs").join("nohess").join("input.hess")).unwrap();
        JobRow::new("nofreq").insert(&db.conn);
        let mut v = results_json(0, 0, 0, 0, "Å");
        v["frequencies"] = Value::Null;
        store_results(&db.conn, "nofreq", &v);
    });
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(2, "get_mode", json!({ "source": "job:m", "mode_index": 6, "include_vector": true, "groups": [[0, 1, 2]] }));
    assert!(!is_error, "{text}");
    let v = json_of(&text);
    assert_eq!((v["source"].clone(), v["mode_index"].clone(), v["atom_count"].clone()), (json!("job:m"), json!(6), json!(19)));
    assert_eq!(v["displacement"].as_array().unwrap().len(), 19);
    assert_eq!(unitless_numeric_keys(&v, &["share", "omitted_share", "displacement"]), Vec::<String>::new(), "[LOW-2] {text}");

    let (text, is_error) =
        c.call_and_wait(3, "get_mode", json!({ "source": "job:m", "mode_index": 6, "compare_to": { "source": "job:m", "mode_index": 6 } }));
    assert!(!is_error, "[ctl:get_mode_hess] {text}");
    let v = json_of(&text);
    let cos = v["compare_to"]["abs_cos"].as_f64().unwrap();
    assert!((cos - 1.0).abs() < 1e-9, "{cos}");
    assert_eq!(v["compare_to"]["source"], json!("job:m"));
    assert_eq!(unitless_numeric_keys(&v, &["share", "omitted_share", "abs_cos", "share_on_atoms"]), Vec::<String>::new(), "{text}");
    let (other, _) =
        c.call_and_wait(4, "get_mode", json!({ "source": "job:m", "mode_index": 6, "compare_to": { "source": "job:m", "mode_index": 7 } }));
    assert!(json_of(&other)["compare_to"]["abs_cos"].as_f64().unwrap() < 1e-6, "mass-weighted modes are orthogonal: {other}");

    let refusals = [
        (json!({ "source": "job:m", "mode_index": 6, "compare_to": { "source": "job:nohess", "mode_index": 6 } }), "second job has no .hess masses"),
        (json!({ "source": "job:m", "mode_index": 6, "compare_to": { "source": "job:neb", "mode_index": 6 } }), "an NEB job"),
        (json!({ "source": "job:m", "mode_index": 3 }), "frequency 0"),
        (json!({ "source": "molecule:water", "mode_index": 6 }), "job:<id> source"),
        (json!({ "source": "job:w", "mode_index": 6 }), "no parsed results"),
        (json!({ "source": "job:nofreq", "mode_index": 6 }), "no normal modes"),
        (json!({ "source": "job:r", "mode_index": 6 }), "do not check"),
    ];
    for (i, (args, why)) in refusals.into_iter().enumerate() {
        let (text, is_error) = c.call_and_wait(10 + i as u64, "get_mode", args);
        assert!(is_error && text.contains(why), "{why}: {text}");
    }
}

/// `compare_geometry` end to end: a stretched O–H is a broken bond between two stored molecules, and a
/// source above 600 atoms compares through `atoms` (the cap counts compared atoms, not the source).
/// NEGATIVE CONTROL (`ctl:compare_tool_source_cap`): read the sources through `get_geometry` (its
/// 600-atom whole-source cap) → the 601-atom source is refused, red.
#[test]
fn compare_geometry_reports_changed_bonds_and_compares_a_large_source_through_atoms() {
    let s = served("rt-compare", |db| {
        molecule(&db.conn, "water", WATER_XYZ, 0, 1);
        molecule(&db.conn, "stretched", "3\nw\nO 0.0 0.0 0.117790\nH 0.0 1.755453 -0.471161\nH 0.0 -0.755453 -0.471161\n", 0, 1);
        grid_molecule(&db.conn, "over", 601);
    });
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(2, "compare_geometry", json!({ "a": "molecule:water", "b": "molecule:stretched" }));
    assert!(!is_error, "{text}");
    let v = json_of(&text);
    assert_eq!((v["a"].clone(), v["bonds_broken_count"].clone(), v["bonds_broken"][0]["atom_b_index"].clone()), (json!("molecule:water"), json!(1), json!(1)));
    assert_eq!(unitless_numeric_keys(&v, &[]), Vec::<String>::new(), "{text}");
    let first_600: Vec<usize> = (0..600).collect();
    let (text, is_error) = c.call_and_wait(3, "compare_geometry", json!({ "a": "molecule:over", "b": "molecule:over", "atoms": first_600 }));
    assert!(!is_error, "[ctl:compare_tool_source_cap] {text}");
    assert_eq!(json_of(&text)["atom_count"], json!(600));
    let (text, is_error) = c.call_and_wait(4, "compare_geometry", json!({ "a": "molecule:over", "b": "molecule:over" }));
    assert!(is_error && text.contains("601 atoms compared"), "{text}");
}

/// `get_goat_ensemble` end to end on the real 108-member dir; member `k` is the frame
/// `job:<id>/goat:<k>` resolves (the parity of item 5); an unfinished job and a non-GOAT job are
/// refused. NEGATIVE CONTROL (`ctl:goat_terminal`): drop the terminal-success check in `goat_job_conn` →
/// the running job is served, red.
#[test]
fn get_goat_ensemble_serves_the_checked_ensemble_with_the_resolvers_indices() {
    let s = served("rt-goat", |db| {
        goat_fixture_job(db, "g", "26716472");
        let dir = goat_dir("26716472");
        JobRow { input: "! XTB GOAT\n", status: "running", job_dir: dir.to_str(), ..JobRow::new("busy") }.insert(&db.conn);
        JobRow { input: WATER_INPUT, status: "completed", job_dir: dir.to_str(), ..JobRow::new("opt") }.insert(&db.conn);
    });
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(2, "get_goat_ensemble", json!({ "job_id": "g", "limit": 200 }));
    assert!(!is_error, "{text}");
    let v = json_of(&text);
    assert_eq!((v["member_count"].clone(), v["population_check"].clone()), (json!(108), json!("matched_orca_percent_total")));
    let members = v["members"].as_array().unwrap();
    let frames = crate::parse::xyz::XyzFile::parse(&goat_read("26716472", "input.finalensemble.xyz")).unwrap().frames_witness();
    for k in [0usize, 54, 107] {
        assert_eq!(members[k]["member_index"], json!(k));
        let (text, is_error) = c.call_and_wait(10 + k as u64, "get_geometry", json!({ "source": format!("job:g/goat:{k}") }));
        assert!(!is_error, "{text}");
        let xyz = json_of(&text)["xyz_ang"].as_str().unwrap().to_string();
        let first = xyz.lines().nth(2).unwrap().split_whitespace().skip(1).map(|t| t.parse::<f64>().unwrap()).collect::<Vec<_>>();
        assert!((0..3).all(|i| (first[i] - frames[k].1[0][i]).abs() < 1e-8), "member {k} is frame {k}: {first:?}");
    }
    assert_eq!(
        unitless_numeric_keys(&v, &["boltzmann_weight_electronic", "offset", "limit", "next_offset"]),
        Vec::<String>::new()
    );
    for (id, why) in [("busy", "not ended in success"), ("opt", "no GOAT keyword"), ("nope", "does not exist")] {
        let (text, is_error) = c.call_and_wait(50, "get_goat_ensemble", json!({ "job_id": id }));
        assert!(is_error && text.contains(why), "[ctl:goat_terminal] {id}: {text}");
    }
}

/// `list_molecules` end to end lists the reagent beside the user's molecule, and `list_groups`
/// filters by `name_equals` (exact) and `name_contains` (substring), counting the matches. NEGATIVE
/// CONTROL (`ctl:groups_name_equals`): `name_equals` matched as a substring → `study 2` is counted
/// as a duplicate of `study`, red.
#[test]
fn list_molecules_includes_reagents_and_list_groups_filters_by_name() {
    let s = served("rt-names", |db| {
        molecule(&db.conn, "water", WATER_XYZ, 0, 1);
        db.conn.execute("INSERT INTO molecules (id, name, xyz, charge, is_reagent) VALUES ('k', 'KOtBu', '1\nK\nK 0 0 0\n', 1, 1)", []).unwrap();
        db.conn.execute_batch("INSERT INTO groups (id, name) VALUES ('g1', 'study'), ('g2', 'study 2'), ('g3', 'Study'), ('g4', 'study');").unwrap();
    });
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(2, "list_molecules", json!({}));
    assert!(!is_error, "{text}");
    let v = json_of(&text);
    let reagent = v["molecules"].as_array().unwrap().iter().find(|m| m["id"] == "k").cloned();
    assert_eq!(reagent.map(|m| (m["is_reagent"].clone(), m["formula"].clone())), Some((json!(true), json!("K"))), "[ctl:molecules_reagents] {text}");
    let (text, _) = c.call_and_wait(3, "list_groups", json!({ "name_equals": "study" }));
    let v = json_of(&text);
    assert_eq!((v["total_count"].clone(), v["groups"].as_array().unwrap().len()), (json!(2), 2), "[ctl:groups_name_equals] {text}");
    let (text, _) = c.call_and_wait(4, "list_groups", json!({ "name_contains": "STUDY" }));
    assert_eq!(json_of(&text)["total_count"], json!(4), "{text}");
}
