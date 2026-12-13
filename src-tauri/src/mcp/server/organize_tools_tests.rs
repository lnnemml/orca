//! The organization writes over the wire (ADR-027, B7 amendment, items 4, 9, 11–14; unit U4 A2):
//! `move_jobs`, `rename_group` and `move_group` registered in the `rmcp` service, served over the
//! real socket by the M3b tests' fixture (`m3b_tools_tests::served`), so every assertion is on what
//! the model receives. Each control is tagged `ctl:<name>` in the test it turns red.

use serde_json::json;

use super::m3b_tools_tests::{json_of, served, tools};
use super::organize_tools::{MOVE_GROUP_DESCRIPTION, MOVE_JOBS_DESCRIPTION, RENAME_GROUP_DESCRIPTION};
use super::service::{INSTRUCTIONS, RECOVERY_SENTENCE};
use crate::mcp::audit::audit_rows_conn;
use crate::mcp::test_db::TestDb;

const ORGANIZE_TOOLS: [&str; 3] = ["move_jobs", "rename_group", "move_group"];

/// Two projects: `p` (`a` › `a1`, and `b`) and `q` (`c`); Anton's job `u1` sits in `a`.
fn tree(db: &TestDb) {
    db.conn
        .execute_batch(
            "INSERT INTO groups (id, name, parent_id) VALUES
                ('p', 'Сультони', NULL), ('a', 'Етап 4', 'p'), ('a1', '03 TS', 'a'), ('b', 'Етап 2', 'p'),
                ('q', 'ISRIB', NULL), ('c', 'a GOAT', 'q');
             UPDATE jobs SET group_id = 'a' WHERE id = 'u1';",
        )
        .unwrap();
}

fn group_of(db: &TestDb, job: &str) -> Option<String> {
    db.conn.query_row("SELECT group_id FROM jobs WHERE id = ?1", [job], |r| r.get(0)).unwrap()
}

/// The three tools are listed with their descriptions (item 11, each with the recovery sentence) and
/// the server's instructions name them; the schemas carry the bounds (item 13), and `move_jobs`'
/// `group_id` is **required and nullable** in the published schema (item 4). NEGATIVE CONTROL
/// (`ctl:schema_required`): drop the struct-level `transform` → `group_id` leaves `required` → red.
#[test]
fn the_organization_writes_are_listed_with_their_schemas() {
    let s = served("org-list", tree);
    let mut c = s.client();
    let tools = tools(&mut c);
    let tool = |name: &str| tools.iter().find(|t| t["name"] == name).cloned().unwrap_or_else(|| panic!("{name} is not listed"));
    for (name, description) in ORGANIZE_TOOLS.iter().zip([MOVE_JOBS_DESCRIPTION, RENAME_GROUP_DESCRIPTION, MOVE_GROUP_DESCRIPTION]) {
        let t = tool(name);
        assert_eq!(t["description"], description);
        assert!(description.contains(RECOVERY_SENTENCE), "{name}");
        assert_eq!(t["inputSchema"]["additionalProperties"], json!(false), "{name}");
        assert!(INSTRUCTIONS.contains(name), "the instructions name {name}");
    }
    // `move_jobs`' text is the amendment's, word for word (item 11): longer than the others.
    assert!(MOVE_JOBS_DESCRIPTION.len() < 800 && RENAME_GROUP_DESCRIPTION.len() < 700 && MOVE_GROUP_DESCRIPTION.len() < 700);
    // ADR-027 B13 amendment, item 8: the second-tightest, 789 of `< 800`, with the 55-byte sentence.
    assert_eq!(MOVE_JOBS_DESCRIPTION.len(), 789, "the measured length of move_jobs' description");

    let schema = |name: &str| tool(name)["inputSchema"].clone();
    let moving = schema("move_jobs");
    let required = moving["required"].as_array().cloned().unwrap_or_default();
    assert!(required.contains(&json!("group_id")) && required.contains(&json!("job_ids")), "[ctl:schema_required] {moving}");
    let group_id = &moving["properties"]["group_id"];
    assert_eq!((group_id["type"].clone(), group_id["maxLength"].clone()), (json!(["string", "null"]), json!(64)), "[ctl:schema_required] {moving}");
    let ids = &moving["properties"]["job_ids"];
    assert_eq!((ids["minItems"].clone(), ids["maxItems"].clone(), ids["uniqueItems"].clone()), (json!(1), json!(100), json!(true)));
    assert_eq!(ids["items"]["maxLength"], json!(64));
    let renaming = schema("rename_group");
    assert_eq!((renaming["properties"]["name"]["maxLength"].clone(), renaming["properties"]["group_id"]["maxLength"].clone()), (json!(200), json!(64)));
    let regrouping = schema("move_group");
    assert_eq!(regrouping["properties"]["new_parent_id"]["type"], json!("string"), "no null: a group cannot be made a project");
    assert!(regrouping["required"].as_array().unwrap().contains(&json!("new_parent_id")));
}

/// An omitted `group_id` is refused and moves nothing; an explicit `null` takes the job out of every
/// group (item 4). NEGATIVE CONTROL (`ctl:omitted_vs_null`): a plain `Option<String>` field (`Some`
/// of it to the core) → an omitted key ungroups → red.
#[test]
fn an_omitted_group_id_is_refused_and_null_ungroups() {
    let s = served("org-null", tree);
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(10, "move_jobs", json!({ "job_ids": ["u1"] }));
    assert!(is_error && text.contains("`group_id` must be given"), "[ctl:omitted_vs_null] {text}");
    assert_eq!(group_of(&s.db, "u1"), Some("a".into()), "[ctl:omitted_vs_null] an omitted group_id ungrouped the job");
    let (text, is_error) = c.call_and_wait(11, "move_jobs", json!({ "job_ids": ["u1"], "group_id": null }));
    assert!(!is_error, "{text}");
    assert_eq!(json_of(&text)["outcome"], "moved");
    assert_eq!(group_of(&s.db, "u1"), None, "null ungroups");
    let (text, is_error) = c.call_and_wait(12, "move_group", json!({ "group_id": "a1", "new_parent_id": null }));
    assert!(is_error && text.contains("invalid type: null"), "move_group takes no null: {text}");
}

/// `groups:changed` (item 9, Rust side): each changing call emits it once, after its commit and with
/// `DbState` released; a policy refusal, an `unchanged` outcome, an argument error and a failed write
/// emit nothing. NEGATIVE CONTROL (`ctl:org_emit`): emit on every `Ok` → the refusal and the
/// `unchanged` calls are announced → red.
#[test]
fn each_change_is_announced_once_and_nothing_else_is() {
    let s = served("org-emit", tree);
    let mut c = s.client();
    let quiet = [
        ("move_jobs", json!({ "job_ids": ["u1"], "group_id": "c" })), // F2: refused, with its row
        ("move_jobs", json!({ "job_ids": ["u1"], "group_id": "a" })), // already there: unchanged
        ("move_jobs", json!({ "job_ids": ["nope"], "group_id": "a" })), // an argument error
        ("rename_group", json!({ "group_id": "p", "name": "mine" })), // a project: refused
        ("rename_group", json!({ "group_id": "a", "name": " Етап 4 " })), // unchanged
        ("move_group", json!({ "group_id": "a1", "new_parent_id": "a" })), // unchanged
        ("move_group", json!({ "group_id": "a", "new_parent_id": "a1" })), // under its own sub-group
    ];
    for (i, (name, args)) in quiet.iter().enumerate() {
        let (text, _) = c.call_and_wait(10 + i as u64, name, args.clone());
        assert_eq!(s.groups.seen(), vec![], "[ctl:org_emit] {name} {args} was announced: {text}");
    }
    let refused_rows = audit_rows_conn(&s.db.conn).unwrap();
    assert_eq!(refused_rows.iter().filter(|r| r.disposition.as_deref() == Some("refused")).count(), 2, "the two policy refusals' rows");

    s.db.conn
        .execute_batch("CREATE TRIGGER no_moves BEFORE UPDATE OF group_id ON jobs BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;")
        .unwrap();
    let (text, is_error) = c.call_and_wait(30, "move_jobs", json!({ "job_ids": ["u1"], "group_id": "b" }));
    assert!(is_error && text.contains("refused by the test"), "{text}");
    assert_eq!(s.groups.seen(), vec![], "[ctl:org_emit] a failed write was announced");
    s.db.conn.execute_batch("DROP TRIGGER no_moves").unwrap();

    let changes = [
        ("move_jobs", json!({ "job_ids": ["u1"], "group_id": "b" }), "moved"),
        ("rename_group", json!({ "group_id": "a", "name": "Етап 4 · K⁺" }), "renamed"),
        ("move_group", json!({ "group_id": "a1", "new_parent_id": "b" }), "moved"),
    ];
    for (i, (name, args, outcome)) in changes.into_iter().enumerate() {
        let (text, is_error) = c.call_and_wait(40 + i as u64, name, args);
        assert!(!is_error && json_of(&text)["outcome"] == outcome, "{name}: {text}");
        let seen = s.groups.seen();
        assert_eq!(seen.len(), i + 1, "{name} is announced once: {seen:?}");
        assert!(seen[i].lock_free, "{name}: DbState was held during the emit");
        let rows_before_emit = seen[i].all_audit_committed;
        assert_eq!(rows_before_emit, 3 + i as i64, "{name}: its row was committed before the emit");
    }
}

/// F1 over the wire: Anton's own job (origin `user`) moves, and the result names the destination's
/// path and its sub-groups (ADR-030 §2.4's warning as a number).
#[test]
fn any_job_moves_and_the_result_names_the_destination() {
    let s = served("org-f1", tree);
    let mut c = s.client();
    let (text, is_error) = c.call_and_wait(10, "move_jobs", json!({ "job_ids": ["u1", "r1"], "group_id": "p" }));
    assert!(!is_error, "{text}");
    let r = json_of(&text);
    assert_eq!((r["group_path"].clone(), r["group_subgroup_count"].clone()), (json!("Сультони"), json!(2)));
    assert_eq!(r["moved"], json!([{ "job_id": "u1", "from_group_id": "a" }, { "job_id": "r1", "from_group_id": null }]));
    assert_eq!(r["unchanged"], json!([]));
}
