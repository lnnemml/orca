//! Tests for `create_group`'s core (ADR-027 decision 7; M3 amendment, items 1 and 3; unit M3b Part
//! A; B7 amendment, items 2, 3 and 14): the bounds, the required parent, the trimmed name, the insert
//! with its audit row in one transaction, and the root-set post-condition. Each control in the
//! session's `m3b_parta_controls.py` names the test it turns red by its tag.

use super::audit::audit_rows_conn;
use super::create_group::*;
use super::test_db::TestDb;
use crate::commands::groups::list_groups_conn;

fn args(name: &str, parent: &str) -> CreateGroupArgs {
    CreateGroupArgs { name: name.into(), parent_id: parent.into() }
}

/// A project Anton made by hand (`parent_id IS NULL`): the only way a test gets one.
fn project(db: &TestDb, id: &str) {
    db.conn.execute("INSERT INTO groups (id, name, created_at) VALUES (?1, 'study', '2000-01-01 00:00:00')", [id]).unwrap();
}

fn count(db: &TestDb, sql: &str) -> i64 {
    db.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// The group is stored trimmed, and its audit row (NULL disposition, the new id) is written with it.
/// Tag `GROUP-ROW`.
#[test]
fn a_group_is_created_trimmed_with_its_audit_row() {
    let db = TestDb::new("group-new");
    project(&db, "p");
    let step = run_create_group(&db.conn, &args("  SN2 study  ", "p")).unwrap();
    assert_eq!((step.name.as_str(), step.parent_id.as_deref()), ("SN2 study", Some("p")));
    let child = run_create_group(&db.conn, &args("TS search", &step.group_id)).unwrap();
    assert_eq!(child.parent_id.as_deref(), Some(step.group_id.as_str()));

    let groups = list_groups_conn(&db.conn).unwrap();
    let mut names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
    names.sort(); // `list_groups_conn` orders by `created_at, id`, and both share a second
    assert_eq!(names, ["SN2 study", "TS search", "study"]);
    let rows = audit_rows_conn(&db.conn).unwrap();
    assert_eq!(rows.len(), 2, "GROUP-ROW: one audit row per created group");
    for (row, group) in rows.iter().zip([&step, &child]) {
        assert_eq!((row.tool.as_str(), row.disposition.as_deref()), (CREATE_GROUP, None));
        assert_eq!((row.job_id.as_deref(), row.grant_id.as_deref()), (None, None));
        assert_eq!(row.reasons.len(), 1);
        assert_eq!((row.reasons[0].row.as_str(), row.reasons[0].message.clone()), ("group", format!("created {}", group.group_id)));
    }
    assert_eq!(rows[0].args, r#"{"name":"  SN2 study  ","parent_id":"p"}"#, "the argument as given");
}

/// No group commits without its row: an audit insert that fails rolls the group back. Tag
/// `GROUP-ONE-TX`.
#[test]
fn a_failed_audit_row_leaves_no_group() {
    let db = TestDb::new("group-onetx");
    project(&db, "p");
    db.conn
        .execute_batch("CREATE TEMP TRIGGER refuse_audit BEFORE INSERT ON mcp_audit BEGIN SELECT RAISE(ABORT, 'audit refused'); END;")
        .unwrap();
    let err = run_create_group(&db.conn, &args("orphan", "p")).unwrap_err();
    assert!(err.to_string().contains("audit refused"), "{err}");
    assert_eq!(list_groups_conn(&db.conn).unwrap().len(), 1, "GROUP-ONE-TX: a group committed without its audit row");
}

/// A parent that does not exist is the core's `NotFound`: refused, nothing written, no row.
#[test]
fn an_unknown_parent_is_refused_with_no_row() {
    let db = TestDb::new("group-parent");
    let err = run_create_group(&db.conn, &args("child", "no-such-group")).unwrap_err();
    assert!(err.to_string().contains("does not exist"), "{err}");
    assert!(list_groups_conn(&db.conn).unwrap().is_empty());
    assert!(audit_rows_conn(&db.conn).unwrap().is_empty());
}

/// The name bound (200 characters, counted as given; multi-byte characters count once) and the
/// empty-after-trim refusal; the `parent_id` bounds, an empty one refused with B7 item 3's message.
/// Each refusal writes nothing. Tags `NAME-BOUND`, `PARENT-EMPTY` (NEGATIVE CONTROL: drop the empty
/// check → the core's "does not exist" instead → red).
#[test]
fn the_bounds_refuse_before_anything_is_written() {
    let db = TestDb::new("group-bounds");
    project(&db, "p");
    let at = "é".repeat(GROUP_NAME_MAX_CHARS);
    assert_eq!(run_create_group(&db.conn, &args(&at, "p")).unwrap().name, at, "200 two-byte characters fit");

    let over = "a".repeat(GROUP_NAME_MAX_CHARS + 1);
    let result = run_create_group(&db.conn, &args(&over, "p"));
    assert!(
        matches!(&result, Err(e) if e.to_string().contains("201 characters; at most 200")),
        "NAME-BOUND: an over-long name was not refused: {result:?}"
    );
    for empty in ["", "   ", "\t\n"] {
        let err = run_create_group(&db.conn, &args(empty, "p")).unwrap_err();
        assert!(err.to_string().contains("`name` is empty"), "{empty:?}: {err}");
    }
    let err = run_create_group(&db.conn, &args("g", "")).unwrap_err();
    assert_eq!(err.to_string(), PARENT_ID_EMPTY, "PARENT-EMPTY");
    assert!(PARENT_ID_EMPTY.contains("projects (top-level groups) are Anton's"));
    let err = run_create_group(&db.conn, &args("g", &"p".repeat(PARENT_ID_MAX_BYTES + 1))).unwrap_err();
    assert!(err.to_string().contains("at most 64"), "{err}");

    assert_eq!(list_groups_conn(&db.conn).unwrap().len(), 2, "only the project and the in-bound group");
    assert_eq!(audit_rows_conn(&db.conn).unwrap().len(), 1, "a refused argument has no row");
}

/// The root-set post-condition (B7 amendment, items 2 and 14): a write that changes the set of
/// projects inside `create_group`'s transaction — here a test seam, a trigger that nulls a group's
/// parent as the new group is inserted — rolls the whole transaction back: an internal error, no new
/// group, no audit row, the nulled parent restored. The same call without the seam commits, so the
/// rollback is the post-condition's. NEGATIVE CONTROL (`ctl:root_set`): drop
/// `check_roots_unchanged` from `create_group_audited_conn` → the group and its row commit and `k`
/// becomes a project → red.
#[test]
fn a_changed_set_of_projects_rolls_create_group_back() {
    let db = TestDb::new("group-roots");
    project(&db, "p");
    db.conn.execute("INSERT INTO groups (id, name, parent_id) VALUES ('k', 'step', 'p')", []).unwrap();
    db.conn
        .execute_batch("CREATE TEMP TRIGGER null_a_parent AFTER INSERT ON groups BEGIN UPDATE groups SET parent_id = NULL WHERE id = 'k'; END;")
        .unwrap();
    let err = run_create_group(&db.conn, &args("doomed", "k"));
    assert!(
        matches!(&err, Err(e) if e.to_string().contains("the set of projects changed inside the transaction (1 gained, 0 lost)")),
        "[ctl:root_set] the root-set post-condition did not fire: {err:?}"
    );
    assert_eq!(count(&db, "SELECT COUNT(*) FROM groups"), 2, "[ctl:root_set] no new group");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM mcp_audit"), 0, "[ctl:root_set] no audit row");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM groups WHERE id = 'k' AND parent_id = 'p'"), 1, "[ctl:root_set] the parent is restored");

    db.conn.execute_batch("DROP TRIGGER null_a_parent").unwrap();
    assert!(run_create_group(&db.conn, &args("fine", "k")).is_ok(), "without the seam the same call commits");
}
