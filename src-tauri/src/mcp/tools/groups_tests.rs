//! Tests for `list_groups` (ADR-027 decision 7; M2 amendment, item 7; B7 amendment, items 10 and 14).

use super::groups::{list_groups, GroupsQuery, GROUPS_MAX, GROUP_NAME_MAX_BYTES};
use super::test_support::{assert_fits, largest_groups, LARGEST_GROUPS_LEAVES};
use super::ToolError;
use crate::mcp::group_tree::GROUP_PATH_MAX_BYTES;
use crate::mcp::test_db::TestDb;

fn page(limit: usize) -> GroupsQuery<'static> {
    GroupsQuery { limit: Some(limit), ..GroupsQuery::default() }
}

/// The study tree of the path tests: a project, two steps, a TS folder and two leaves under it, and
/// a second project.
fn study(db: &TestDb) {
    db.conn
        .execute_batch(
            "INSERT INTO groups (id, name, parent_id, created_at) VALUES
                ('root', 'Сультони', NULL, '2026-11-20 10:00:00'),
                ('e4', 'Етап 4', 'root', '2026-11-20 10:00:01'),
                ('k2', 'Крок 2 · K⁺(DMF)ₙ', 'e4', '2026-11-20 10:00:02'),
                ('ts', '03 TS C–C', 'k2', '2026-11-20 10:00:03'),
                ('sol', 'a SOLVATOR xTB', 'ts', '2026-11-20 10:00:04'),
                ('sp1', 'b SP r2SCAN-3c', 'ts', '2026-11-20 10:00:05'),
                ('isrib', 'ISRIB', NULL, '2026-11-20 10:00:06'),
                ('isrib-a', 'a GOAT xTB', 'isrib', '2026-11-20 10:00:07');",
        )
        .unwrap();
}

fn ids(p: &super::groups::GroupsPage) -> Vec<&str> {
    p.groups.iter().map(|g| g.id.as_str()).collect()
}

#[test]
fn groups_page_in_creation_order_with_their_parents() {
    let db = TestDb::new("tools-groups");
    db.conn
        .execute_batch(
            "INSERT INTO groups (id, name, parent_id, created_at) VALUES
                ('a', 'study', NULL, '2026-11-20 10:00:00'),
                ('b', 'scans', 'a', '2026-11-20 10:00:01'),
                ('c', 'tss', 'a', '2026-11-20 10:00:02');",
        )
        .unwrap();
    let p = list_groups(&db.conn, &page(2)).unwrap();
    assert_eq!(ids(&p), ["a", "b"]);
    assert_eq!((p.total_count, p.next_offset), (3, Some(2)));
    assert_eq!(p.groups[1].parent_id.as_deref(), Some("a"));
    let rest = list_groups(&db.conn, &GroupsQuery { offset: p.next_offset, ..page(2) }).unwrap();
    assert_eq!((rest.groups.len(), rest.groups[0].id.as_str(), rest.next_offset), (1, "c", None));
}

/// Each group carries its project and its path, root first, as `formatGroupPath` writes it (the
/// depth-4 group `sol`).
#[test]
fn each_group_has_its_project_and_path() {
    let db = TestDb::new("tools-groups-path");
    study(&db);
    let p = list_groups(&db.conn, &GroupsQuery::default()).unwrap();
    let sol = p.groups.iter().find(|g| g.id == "sol").unwrap();
    assert_eq!(
        (sol.project_id.as_str(), sol.path.as_str(), sol.path_truncated),
        ("root", "Сультони › Етап 4 › Крок 2 · K⁺(DMF)ₙ › 03 TS C–C › a SOLVATOR xTB", false)
    );
    let root = p.groups.iter().find(|g| g.id == "root").unwrap();
    assert_eq!((root.project_id.as_str(), root.path.as_str()), ("root", "Сультони"));
    assert_eq!(p.groups.iter().find(|g| g.id == "isrib-a").unwrap().project_id, "isrib");
}

/// `project` keeps one project's groups (the project included); an id that is not a project is
/// refused naming its project; an unknown or out-of-bounds one is refused.
#[test]
fn the_project_filter_takes_a_project_only() {
    let db = TestDb::new("tools-groups-project");
    study(&db);
    let q = |project: &str| list_groups(&db.conn, &GroupsQuery { project: Some(project), ..GroupsQuery::default() });
    let p = q("isrib").unwrap();
    assert_eq!((ids(&p), p.total_count), (vec!["isrib", "isrib-a"], 2));
    assert_eq!(q("root").unwrap().total_count, 6);

    let err = q("ts").unwrap_err().to_string();
    assert!(err.contains("`project` ts is not a project") && err.contains("its project is root"), "{err}");
    let err = q("nope").unwrap_err().to_string();
    assert!(err.contains("`project` nope does not exist"), "{err}");
    assert!(q("").unwrap_err().to_string().contains("`project` is empty"));
    assert!(q(&"p".repeat(65)).unwrap_err().to_string().contains("at most 64"));
    assert_eq!(q(&"p".repeat(64)).unwrap_err().to_string(), format!("`project` {} does not exist", "p".repeat(64)));
}

/// `path_contains` is the picker's ordered-token rule, applied with the other filters before
/// paging, so `total_count` counts the matches.
#[test]
fn path_contains_filters_by_ordered_tokens_before_paging() {
    let db = TestDb::new("tools-groups-path-contains");
    study(&db);
    let q = |path: &str, name: Option<&'static str>, limit: Option<usize>| {
        list_groups(&db.conn, &GroupsQuery { path_contains: Some(path), name_contains: name, limit, ..GroupsQuery::default() })
            .unwrap()
    };
    assert_eq!(ids(&q("2 03 sol", None, None)), ["sol"]);
    assert!(q("sol 03", None, None).groups.is_empty());
    assert_eq!(ids(&q("k+ 03", None, None)), ["ts", "sol", "sp1"], "NFKC: k+ finds K⁺");
    let first = q("03", None, Some(1));
    assert_eq!((ids(&first), first.total_count, first.next_offset), (vec!["ts"], 3, Some(1)));
    assert_eq!(ids(&q("03", Some("SP"), None)), ["sp1"], "AND with name_contains");
    assert_eq!(q("", None, None).total_count, 8, "an empty query matches everything");

    let over = list_groups(&db.conn, &GroupsQuery { path_contains: Some(&"й".repeat(201)), ..GroupsQuery::default() });
    assert!(matches!(&over, Err(ToolError::Refused(m)) if m.contains("path_contains is longer than 200")), "{over:?}");
}

/// A dangling parent or a cycle refuses the whole call: no page with a wrong path or project.
#[test]
fn a_corrupt_hierarchy_refuses_the_call() {
    let db = TestDb::new("tools-groups-cycle");
    study(&db);
    db.conn.execute("UPDATE groups SET parent_id = 'sol' WHERE id = 'e4'", []).unwrap();
    let err = list_groups(&db.conn, &GroupsQuery::default()).unwrap_err().to_string();
    assert!(err.contains("group hierarchy is corrupt") && err.contains("a cycle"), "{err}");

    let db = TestDb::new("tools-groups-dangling");
    db.conn.execute_batch("PRAGMA foreign_keys = OFF; INSERT INTO groups (id, name, parent_id) VALUES ('o', 'orphan', 'gone');").unwrap();
    let err = list_groups(&db.conn, &GroupsQuery::default()).unwrap_err().to_string();
    assert!(err.contains("group hierarchy is corrupt") && err.contains("parent gone does not exist"), "{err}");
}

/// The largest page fits: 300 leaves whose paths reach the 360-byte cut (a chain of 10 under the
/// project, 5,000 control characters a name), 36-character ids, asked for 1,000 — clamped to the
/// page of 50, and the result's `limit` says so. NEGATIVE CONTROL (`ctl:groups_cap`): `GROUPS_MAX`
/// back to 100 → ≈ 73 KB → over the cap → red.
#[test]
fn the_largest_list_groups_page_fits_under_the_cap() {
    let db = TestDb::new("tools-groups-big");
    largest_groups(&db.conn);
    let p = list_groups(&db.conn, &page(1_000)).expect("[ctl:groups_cap] the largest page is served");
    assert_fits(&p, "[ctl:groups_cap]");
    assert_eq!((p.groups.len(), p.limit, p.total_count), (GROUPS_MAX, GROUPS_MAX, LARGEST_GROUPS_LEAVES + 11), "[ctl:groups_cap]");
    assert!(LARGEST_GROUPS_LEAVES >= 2 * GROUPS_MAX, "at least 100 rows at the path cut");
    for g in &p.groups {
        assert!(g.path_truncated && g.name_truncated, "{}: every row is at its cuts", g.id);
        assert!(serde_json::to_string(&g.path).unwrap().len() - 2 <= GROUP_PATH_MAX_BYTES);
        assert!(g.name.len() <= GROUP_NAME_MAX_BYTES);
    }
}
