//! Tests for the organization writes' cores (ADR-027, B7 amendment, items 2, 4–8 and 14; unit U4
//! A2): `move_jobs`, `rename_group`, `move_group`. Each control is tagged `ctl:<name>` in the test it
//! turns red; the `log.md` entry names the edit and the red line.

use rusqlite::Connection;

use super::audit::audit_rows_conn;
use super::organize::*;
use super::test_db::{grant, TestDb};
use super::tools::{result_text, size_of_text, ToolError, RESULT_CAP_BYTES, REFUSAL_MAX_BYTES};

/// Two projects: `p` (`a` › `a1`, and `b`) and `q` (`c`).
fn tree(db: &TestDb) {
    db.conn
        .execute_batch(
            "INSERT INTO groups (id, name, parent_id, created_at) VALUES
                ('p', 'Сультони', NULL, '2026-12-01 10:00:00'),
                ('a', 'Етап 4', 'p', '2026-12-01 10:00:01'),
                ('a1', '03 TS', 'a', '2026-12-01 10:00:02'),
                ('b', 'Етап 2', 'p', '2026-12-01 10:00:03'),
                ('q', 'ISRIB', NULL, '2026-12-01 10:00:04'),
                ('c', 'a GOAT', 'q', '2026-12-01 10:00:05');",
        )
        .unwrap();
}

fn file(db: &TestDb, job: &str, group: Option<&str>) {
    db.conn.execute("UPDATE jobs SET group_id = ?1 WHERE id = ?2", rusqlite::params![group, job]).unwrap();
}

fn group_of(conn: &Connection, job: &str) -> Option<String> {
    conn.query_row("SELECT group_id FROM jobs WHERE id = ?1", [job], |r| r.get(0)).unwrap()
}

fn rows(db: &TestDb) -> usize {
    audit_rows_conn(&db.conn).unwrap().len()
}

fn moving(ids: &[&str], group: Option<Option<&str>>) -> MoveJobsArgs {
    MoveJobsArgs { job_ids: ids.iter().map(|s| s.to_string()).collect(), group_id: group.map(|g| g.map(str::to_string)) }
}

fn parent_of(db: &TestDb, id: &str) -> Option<String> {
    db.conn.query_row("SELECT parent_id FROM groups WHERE id = ?1", [id], |r| r.get(0)).unwrap()
}

fn name_of(db: &TestDb, id: &str) -> String {
    db.conn.query_row("SELECT name FROM groups WHERE id = ?1", [id], |r| r.get(0)).unwrap()
}

// ----- move_jobs -----

/// A move files each job not already there, with one row per moved job (F4: its previous group), and
/// answers the destination's path and sub-group count, `moved` in argument order and `unchanged`.
/// F1: a job of any origin moves (Anton's `j1`, Claude's `m1`).
#[test]
fn move_jobs_files_each_job_with_its_row() {
    let db = TestDb::new("org-move");
    tree(&db);
    let g = grant(&db.conn, 5, 2);
    db.job("j1", "completed", None);
    db.job("m1", "completed", Some(&g.id));
    db.job("j3", "completed", None);
    file(&db, "j1", Some("a1"));
    file(&db, "j3", Some("a"));
    let r = run_move_jobs(&db.conn, &moving(&["j1", "m1", "j3"], Some(Some("a")))).unwrap();
    let MoveJobsResult::Moved { destination, moved, unchanged } = &r else { panic!("{r:?}") };
    assert_eq!(
        (destination.group_id.as_deref(), destination.group_path.as_deref(), destination.group_subgroup_count),
        (Some("a"), Some("Сультони › Етап 4"), Some(1))
    );
    assert_eq!(
        moved,
        &vec![
            MovedJob { job_id: "j1".into(), from_group_id: Some("a1".into()) },
            MovedJob { job_id: "m1".into(), from_group_id: None }
        ]
    );
    assert_eq!(unchanged, &vec!["j3".to_string()]);
    assert_eq!((group_of(&db.conn, "j1"), group_of(&db.conn, "m1")), (Some("a".into()), Some("a".into())), "F1: any origin moves");

    let audit = audit_rows_conn(&db.conn).unwrap();
    assert_eq!(audit.len(), 2, "F4: one row per moved job, none for the unchanged one");
    assert_eq!((audit[0].tool.as_str(), audit[0].disposition.as_deref(), audit[0].job_id.as_deref()), (MOVE_JOBS, None, Some("j1")));
    assert_eq!(audit[0].args, r#"{"call_job_count":3,"group_id":"a","job_id":"j1"}"#);
    assert_eq!((audit[0].reasons[0].row.as_str(), audit[0].reasons[0].message.as_str()), ("moved", "from a1 to a"));
    assert_eq!((audit[1].job_id.as_deref(), audit[1].reasons[0].message.as_str()), (Some("m1"), "from none to a"));
    let json = result_text(&r).unwrap();
    assert!(json.starts_with(r#"{"outcome":"moved","group_id":"a","group_path":"#), "{json}");
}

/// An explicit `null` takes the jobs out of every group (ADR-030 §7's "or none"), whatever their
/// project; the destination is null.
#[test]
fn a_null_group_takes_the_jobs_out_of_every_group() {
    let db = TestDb::new("org-null");
    tree(&db);
    db.job("j1", "completed", None);
    db.job("j2", "completed", None);
    file(&db, "j1", Some("a"));
    file(&db, "j2", Some("c"));
    let r = run_move_jobs(&db.conn, &moving(&["j1", "j2"], Some(None))).unwrap();
    let MoveJobsResult::Moved { destination, moved, .. } = &r else { panic!("{r:?}") };
    assert_eq!((destination.group_id.clone(), destination.group_path.clone(), destination.group_subgroup_count), (None, None, None));
    assert_eq!(moved.len(), 2);
    assert_eq!((group_of(&db.conn, "j1"), group_of(&db.conn, "j2")), (None, None));
    assert_eq!(audit_rows_conn(&db.conn).unwrap()[1].reasons[0].message, "from c to none");
}

/// Every job already in the destination: outcome `unchanged`, nothing written, no row.
#[test]
fn move_jobs_already_there_is_unchanged_with_no_row() {
    let db = TestDb::new("org-unchanged");
    tree(&db);
    db.job("j1", "completed", None);
    db.job("j2", "completed", None);
    file(&db, "j1", Some("b"));
    file(&db, "j2", Some("b"));
    let r = run_move_jobs(&db.conn, &moving(&["j1", "j2"], Some(Some("b")))).unwrap();
    assert!(matches!(&r, MoveJobsResult::Unchanged { unchanged, .. } if unchanged.len() == 2), "{r:?}");
    assert_eq!(rows(&db), 0);
    db.job("j3", "completed", None);
    let r = run_move_jobs(&db.conn, &moving(&["j3"], Some(None))).unwrap();
    assert!(matches!(r, MoveJobsResult::Unchanged { .. }), "an ungrouped job to null is unchanged");
}

/// The bounds and the omitted `group_id` are argument errors before anything is read: no row, no
/// move.
#[test]
fn move_jobs_bounds_and_an_omitted_group_are_refused() {
    let db = TestDb::new("org-bounds");
    tree(&db);
    db.job("j1", "completed", None);
    let hundred_one: Vec<String> = (0..=MOVE_JOBS_MAX).map(|i| format!("j{i}")).collect();
    let refs: Vec<&str> = hundred_one.iter().map(String::as_str).collect();
    let long = "x".repeat(ID_MAX_BYTES + 1);
    let cases: Vec<(MoveJobsArgs, &str)> = vec![
        (moving(&["j1"], None), "`group_id` must be given"),
        (moving(&[], Some(Some("a"))), "`job_ids` is empty"),
        (moving(&refs, Some(Some("a"))), "holds 101 ids; at most 100"),
        (moving(&["j1", "j1"], Some(Some("a"))), "names j1 twice"),
        (moving(&[""], Some(Some("a"))), "`job_ids` holds an empty id"),
        (moving(&[long.as_str()], Some(Some("a"))), "holds an id of 65 bytes; at most 64"),
        (moving(&["j1"], Some(Some(""))), "`group_id` is empty"),
        (moving(&["j1"], Some(Some("nope"))), "group nope does not exist"),
    ];
    for (args, says) in cases {
        let r = run_move_jobs(&db.conn, &args);
        assert!(matches!(&r, Err(ToolError::Refused(m)) if m.contains(says)), "{says}: {r:?}");
    }
    assert_eq!((rows(&db), group_of(&db.conn, "j1")), (0, None));
}

/// Unknown ids: the message puts the missing count first, then at most 5 ids, each cut to 40 bytes,
/// within the 600-byte refusal cut even with 64-byte escape-heavy ids; an unknown 100th id moves none.
#[test]
fn unknown_job_ids_are_counted_and_move_nothing() {
    let db = TestDb::new("org-missing");
    tree(&db);
    let ids: Vec<String> = (0..99).map(|i| format!("j{i}")).collect();
    for id in &ids {
        db.job(id, "completed", None);
    }
    let mut call = ids.clone();
    call.push("ghost".into());
    let r = run_move_jobs(&db.conn, &MoveJobsArgs { job_ids: call, group_id: Some(Some("a".into())) });
    assert!(matches!(&r, Err(ToolError::Refused(m)) if m == "1 job id does not exist: ghost; no job was moved"), "{r:?}");
    assert!(ids.iter().all(|id| group_of(&db.conn, id).is_none()), "an unknown 100th id moved some job");

    let wide: Vec<String> = (0..7).map(|i| format!("{i}{}", "\u{1}".repeat(ID_MAX_BYTES - 1))).collect();
    let r = run_move_jobs(&db.conn, &MoveJobsArgs { job_ids: wide, group_id: Some(Some("a".into())) });
    let Err(ToolError::Refused(m)) = &r else { panic!("{r:?}") };
    assert!(m.starts_with("7 job ids do not exist: ") && m.ends_with(" and 2 more; no job was moved"), "{m}");
    assert_eq!(m.matches('…').count(), MISSING_SHOWN, "five ids shown, each cut: {m}");
    assert!(serde_json::to_string(m).unwrap().len() <= REFUSAL_MAX_BYTES, "within the refusal cut");
    assert_eq!(rows(&db), 0);
}

/// F2 (item 4): a job filed in one project cannot go to another in one call. The result is `outcome:
/// "refused"` with one reason per offending job (its project named), exactly **one** `refused` row
/// commits (`job_id` NULL, the whole call in `args`), and no job moves — a job from no group, which
/// may go anywhere, included. NEGATIVE CONTROLS: `ctl:f2` (drop the project check → the move commits →
/// red); `ctl:policy_row` (`refuse_with_row` returns a tool error instead → no row → red).
#[test]
fn a_move_across_projects_is_refused_with_one_row() {
    let db = TestDb::new("org-f2");
    tree(&db);
    let ids: Vec<String> = (0..100).map(|i| format!("j{i}")).collect();
    for id in &ids {
        db.job(id, "completed", None);
    }
    file(&db, "j0", None);
    for id in &ids[1..99] {
        file(&db, id, Some("c"));
    }
    file(&db, "j99", Some("a")); // the 100th: in project p, the destination is in q
    let r = run_move_jobs(&db.conn, &MoveJobsArgs { job_ids: ids.clone(), group_id: Some(Some("c".into())) });
    let Ok(MoveJobsResult::Refused(refusal)) = &r else { panic!("[ctl:f2] [ctl:policy_row] not refused: {r:?}") };
    assert_eq!(refusal.reasons_count, 1);
    assert_eq!(refusal.reasons[0].message, "j99 is in project p; the destination is in q");
    let audit = audit_rows_conn(&db.conn).unwrap();
    assert_eq!(audit.len(), 1, "[ctl:policy_row] exactly one row");
    assert_eq!((audit[0].tool.as_str(), audit[0].disposition.as_deref(), audit[0].job_id.as_deref()), (MOVE_JOBS, Some("refused"), None));
    assert!(audit[0].args.starts_with(r#"{"group_id":"c","job_ids":["j0","j1","#), "{}", audit[0].args);
    assert_eq!((group_of(&db.conn, "j0"), group_of(&db.conn, "j99")), (None, Some("a".into())), "[ctl:f2] nothing moved");

    // Many offenders: each named with its project, at most 20 and a counted "more".
    for id in &ids[1..99] {
        file(&db, id, Some("a1"));
    }
    let r = run_move_jobs(&db.conn, &MoveJobsArgs { job_ids: ids, group_id: Some(Some("c".into())) }).unwrap();
    let MoveJobsResult::Refused(refusal) = &r else { panic!("{r:?}") };
    assert_eq!((refusal.reasons_count, refusal.reasons.len(), refusal.reasons[20].row.as_str()), (99, 21, "more"));
    assert!(size_of_text(&result_text(&r).unwrap()) <= RESULT_CAP_BYTES);
}

/// All or nothing inside (d): the app's move fails at the 100th job (a TEMP TRIGGER aborts its
/// update) → the first 99 are unmoved and no row is written. NEGATIVE CONTROL (`ctl:all_or_nothing`):
/// commit per job (`COMMIT; BEGIN IMMEDIATE` after each move) → the first 99 stay moved → red.
#[test]
fn a_failure_at_the_hundredth_job_moves_none() {
    let db = TestDb::new("org-atomic");
    tree(&db);
    let ids: Vec<String> = (0..100).map(|i| format!("j{i:02}")).collect();
    for id in &ids {
        db.job(id, "completed", None);
    }
    db.conn
        .execute_batch("CREATE TEMP TRIGGER fail_99 BEFORE UPDATE OF group_id ON jobs WHEN NEW.id = 'j99' BEGIN SELECT RAISE(ABORT, 'the 100th move fails'); END;")
        .unwrap();
    let r = run_move_jobs(&db.conn, &MoveJobsArgs { job_ids: ids.clone(), group_id: Some(Some("b".into())) });
    assert!(matches!(&r, Err(ToolError::App(e)) if e.to_string().contains("the 100th move fails")), "{r:?}");
    let moved = ids.iter().filter(|id| group_of(&db.conn, id).is_some()).count();
    assert_eq!((moved, rows(&db)), (0, 0), "[ctl:all_or_nothing] jobs stayed moved or rows were written");
}

/// The re-read post-condition (e): a seam that undoes the last job's move inside the transaction (a
/// TEMP TRIGGER resets its group) → an internal error, nothing moved, no row. NEGATIVE CONTROL
/// (`ctl:move_reread`): drop the re-read check → the call commits with `j2` left behind → red.
#[test]
fn a_skipped_move_fails_the_re_read() {
    let db = TestDb::new("org-reread");
    tree(&db);
    for id in ["j1", "j2"] {
        db.job(id, "completed", None);
    }
    db.conn
        .execute_batch("CREATE TEMP TRIGGER undo_j2 AFTER UPDATE OF group_id ON jobs WHEN NEW.id = 'j2' BEGIN UPDATE jobs SET group_id = OLD.group_id WHERE id = NEW.id; END;")
        .unwrap();
    let r = run_move_jobs(&db.conn, &moving(&["j1", "j2"], Some(Some("b"))));
    assert!(matches!(&r, Err(ToolError::App(e)) if e.to_string().contains("job j2 is in group none after the move, not b")), "[ctl:move_reread] {r:?}");
    assert_eq!((group_of(&db.conn, "j1"), rows(&db)), (None, 0), "[ctl:move_reread] rolled back");
}

/// The largest results: 100 moved jobs with 64-byte ids, each leaving a 64-byte group, into a
/// destination whose path is at the 360-byte cut — under the cap.
#[test]
fn the_largest_move_jobs_result_fits_under_the_cap() {
    let db = TestDb::new("org-cap");
    let name = "\u{1}".repeat(2_000);
    let mut parent: Option<String> = None;
    for depth in 0..=10 {
        let id = format!("{depth:-<64}");
        db.conn.execute("INSERT INTO groups (id, name, parent_id) VALUES (?1, ?2, ?3)", rusqlite::params![id, name, parent]).unwrap();
        parent = Some(id);
    }
    let from = format!("{:x<64}", "from");
    let project = format!("{:-<64}", 0);
    db.conn.execute("INSERT INTO groups (id, name, parent_id) VALUES (?1, 'f', ?2)", [&from, &project]).unwrap();
    let ids: Vec<String> = (0..100).map(|i| format!("{i:j<64}")).collect();
    for id in &ids {
        db.job(id, "completed", None);
        file(&db, id, Some(&from));
    }
    let r = run_move_jobs(&db.conn, &MoveJobsArgs { job_ids: ids, group_id: Some(parent) }).expect("the largest move is served");
    let MoveJobsResult::Moved { destination, moved, .. } = &r else { panic!("{r:?}") };
    assert!(destination.group_path_truncated && moved.len() == 100);
    let bytes = size_of_text(&result_text(&r).unwrap());
    assert!(bytes <= RESULT_CAP_BYTES, "{bytes} bytes");
}

// ----- rename_group -----

/// A rename stores the trimmed name, writes one row with the previous name (undo by hand), and
/// answers the group with its path. A name equal to the stored one is `unchanged` with no row.
#[test]
fn rename_group_stores_the_trimmed_name_with_its_row() {
    let db = TestDb::new("org-rename");
    tree(&db);
    let r = run_rename_group(&db.conn, &RenameGroupArgs { group_id: "a".into(), name: "  Етап 4 · K⁺  ".into() }).unwrap();
    assert_eq!(
        r,
        RenameGroupResult::Renamed { group_id: "a".into(), name: "Етап 4 · K⁺".into(), path: "Сультони › Етап 4 · K⁺".into(), path_truncated: false }
    );
    assert_eq!(name_of(&db, "a"), "Етап 4 · K⁺");
    let audit = audit_rows_conn(&db.conn).unwrap();
    assert_eq!((audit.len(), audit[0].tool.as_str(), audit[0].disposition.as_deref()), (1, RENAME_GROUP, None));
    assert_eq!(audit[0].args, r#"{"group_id":"a","name":"  Етап 4 · K⁺  ","previous_name":"Етап 4"}"#);
    assert_eq!(audit[0].reasons[0].message, "renamed a");

    let again = run_rename_group(&db.conn, &RenameGroupArgs { group_id: "a".into(), name: " Етап 4 · K⁺".into() }).unwrap();
    assert!(matches!(again, RenameGroupResult::Unchanged { .. }), "{again:?}");
    assert_eq!(rows(&db), 1, "unchanged writes no row");

    for (args, says) in [
        (RenameGroupArgs { group_id: "nope".into(), name: "x".into() }, "group nope does not exist"),
        (RenameGroupArgs { group_id: "a".into(), name: "   ".into() }, "`name` is empty"),
        (RenameGroupArgs { group_id: "a".into(), name: "n".repeat(201) }, "201 characters; at most 200"),
        (RenameGroupArgs { group_id: String::new(), name: "x".into() }, "`group_id` is empty"),
    ] {
        let r = run_rename_group(&db.conn, &args);
        assert!(matches!(&r, Err(ToolError::Refused(m)) if m.contains(says)), "{says}: {r:?}");
    }
    assert_eq!(rows(&db), 1, "an argument error writes no row");
}

/// A project cannot be renamed (item 2): a policy refusal with one row, the name untouched.
/// NEGATIVE CONTROL (`ctl:rename_root`): drop the project check → the project is renamed → red.
#[test]
fn a_project_is_not_renamed() {
    let db = TestDb::new("org-rename-root");
    tree(&db);
    let r = run_rename_group(&db.conn, &RenameGroupArgs { group_id: "p".into(), name: "mine now".into() }).unwrap();
    let RenameGroupResult::Refused(refusal) = &r else { panic!("[ctl:rename_root] {r:?}") };
    assert_eq!(refusal.reasons[0].message, "p is a project; projects are Anton's");
    assert_eq!(name_of(&db, "p"), "Сультони", "[ctl:rename_root] the project was renamed");
    let audit = audit_rows_conn(&db.conn).unwrap();
    assert_eq!((audit.len(), audit[0].disposition.as_deref(), audit[0].job_id.as_deref()), (1, Some("refused"), None));
}

/// The stored-name post-condition: a seam that stores the untrimmed name (a TEMP TRIGGER pads it)
/// → an internal error, the name and the row rolled back. NEGATIVE CONTROL (`ctl:rename_reread`):
/// drop the re-read check → the padded name commits → red.
#[test]
fn a_rename_stored_otherwise_rolls_back() {
    let db = TestDb::new("org-rename-seam");
    tree(&db);
    db.conn
        .execute_batch("CREATE TEMP TRIGGER pad AFTER UPDATE OF name ON groups BEGIN UPDATE groups SET name = ' ' || NEW.name || ' ' WHERE id = NEW.id; END;")
        .unwrap();
    let r = run_rename_group(&db.conn, &RenameGroupArgs { group_id: "a".into(), name: "Етап 5".into() });
    assert!(matches!(&r, Err(ToolError::App(e)) if e.to_string().contains("stored as another name")), "[ctl:rename_reread] {r:?}");
    assert_eq!((name_of(&db, "a"), rows(&db)), ("Етап 4".to_string(), 0), "[ctl:rename_reread] rolled back");
}

// ----- move_group -----

/// A move re-parents the group within its project, writes one row with the previous parent, and
/// answers the new path. The same parent is `unchanged` with no row.
#[test]
fn move_group_reparents_within_the_project_with_its_row() {
    let db = TestDb::new("org-move-group");
    tree(&db);
    let r = run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "b".into() }).unwrap();
    assert_eq!(
        r,
        MoveGroupResult::Moved {
            group_id: "a1".into(),
            parent_id: "b".into(),
            previous_parent_id: "a".into(),
            project_id: "p".into(),
            path: "Сультони › Етап 2 › 03 TS".into(),
            path_truncated: false
        }
    );
    let audit = audit_rows_conn(&db.conn).unwrap();
    assert_eq!(audit[0].args, r#"{"group_id":"a1","new_parent_id":"b","previous_parent_id":"a"}"#);
    assert_eq!((audit[0].tool.as_str(), audit[0].reasons[0].message.as_str()), (MOVE_GROUP, "moved a1 from a to b"));
    let again = run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "b".into() }).unwrap();
    assert!(matches!(again, MoveGroupResult::Unchanged { .. }), "{again:?}");
    assert_eq!(rows(&db), 1);
    let r = run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "nope".into() });
    assert!(matches!(&r, Err(ToolError::Refused(m)) if m == "group nope does not exist"), "{r:?}");
}

/// Item 2 and F2: a project cannot be moved, and a group cannot leave its project — each a policy
/// refusal with one row, nothing moved. NEGATIVE CONTROL (`ctl:move_group_f2`): drop the project
/// check → no refusal (the move reaches the core, and the project post-condition fails it) → red.
#[test]
fn a_project_or_a_move_across_projects_is_refused() {
    let db = TestDb::new("org-move-group-f2");
    tree(&db);
    let r = run_move_group(&db.conn, &MoveGroupArgs { group_id: "p".into(), new_parent_id: "c".into() }).unwrap();
    assert!(matches!(&r, MoveGroupResult::Refused(f) if f.reasons[0].message == "p is a project; projects are Anton's"), "{r:?}");
    let r = run_move_group(&db.conn, &MoveGroupArgs { group_id: "a".into(), new_parent_id: "c".into() });
    assert!(
        matches!(&r, Ok(MoveGroupResult::Refused(f)) if f.reasons[0].message == "a is in project p; the destination is in q"),
        "[ctl:move_group_f2] {r:?}"
    );
    assert_eq!((parent_of(&db, "p"), parent_of(&db, "a")), (None, Some("p".into())), "[ctl:move_group_f2] nothing moved");
    let audit = audit_rows_conn(&db.conn).unwrap();
    assert_eq!(audit.iter().map(|a| a.disposition.as_deref()).collect::<Vec<_>>(), [Some("refused"), Some("refused")]);
}

/// The cycle check runs in the MCP layer: a group under itself or its own sub-group is an argument
/// error (`refused`, no row), not the core's `Backend` error surfacing as an internal one. NEGATIVE
/// CONTROL (`ctl:cycle`): drop the MCP-layer check → `ToolError::App(Backend …)` → red.
#[test]
fn a_group_cannot_go_under_itself_or_its_sub_group() {
    let db = TestDb::new("org-cycle");
    tree(&db);
    for to in ["a", "a1"] {
        let r = run_move_group(&db.conn, &MoveGroupArgs { group_id: "a".into(), new_parent_id: to.into() });
        assert!(matches!(&r, Err(ToolError::Refused(m)) if m.ends_with(UNDER_ITSELF)), "[ctl:cycle] {to}: {r:?}");
        // ADR-030 U4 carried LOW C: the moved group is named first. NEGATIVE CONTROL
        // (`ctl:cycle_order`): name the new parent first again → red.
        let want = format!("group a cannot go under {to}: {UNDER_ITSELF}");
        assert!(matches!(&r, Err(ToolError::Refused(m)) if *m == want), "[ctl:cycle_order] {to}: {r:?}");
    }
    assert_eq!((parent_of(&db, "a"), rows(&db)), (Some("p".into()), 0));
}

/// The stored-parent post-condition: a seam that writes another parent (a TEMP TRIGGER re-parents
/// `a1` under `p` right after the core put it under `b`) → an internal error, rolled back.
/// NEGATIVE CONTROL (`ctl:move_group_reread`): drop the parent re-read → the wrong parent commits → red.
#[test]
fn a_group_moved_elsewhere_rolls_back() {
    let db = TestDb::new("org-move-group-seam");
    tree(&db);
    db.conn
        .execute_batch("CREATE TEMP TRIGGER elsewhere AFTER UPDATE OF parent_id ON groups WHEN NEW.id = 'a1' BEGIN UPDATE groups SET parent_id = 'p' WHERE id = NEW.id; END;")
        .unwrap();
    let r = run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "b".into() });
    assert!(matches!(&r, Err(ToolError::App(e)) if e.to_string().contains("is not under b after the move")), "[ctl:move_group_reread] {r:?}");
    assert_eq!((parent_of(&db, "a1"), rows(&db)), (Some("a".into()), 0), "[ctl:move_group_reread] rolled back");
}

/// A corrupt hierarchy is an internal error, never a pass (item 4's F2 walk, item 6's walk).
#[test]
fn a_corrupt_hierarchy_is_an_internal_error() {
    let db = TestDb::new("org-corrupt");
    tree(&db);
    db.job("j1", "completed", None);
    db.conn.execute("UPDATE groups SET parent_id = 'a1' WHERE id = 'a'", []).unwrap(); // a ↔ a1
    let r = run_move_jobs(&db.conn, &moving(&["j1"], Some(Some("a"))));
    assert!(matches!(&r, Err(ToolError::App(e)) if e.to_string().contains("group hierarchy is corrupt")), "{r:?}");
    let r = run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "b".into() });
    assert!(matches!(&r, Err(ToolError::App(e)) if e.to_string().contains("group hierarchy is corrupt")), "{r:?}");
    assert_eq!(rows(&db), 0);
}

// ----- shared: the root set, the audit row in the change's transaction -----

/// The root-set post-condition in each write (item 2): a seam that nulls a group's parent inside the
/// transaction (a TEMP TRIGGER on the change) → an internal error, the change and its row rolled
/// back. NEGATIVE CONTROL (`ctl:org_root_set`): drop `check_roots_unchanged` from the three cores →
/// each change commits and `c` becomes a project → red.
#[test]
fn a_changed_set_of_projects_rolls_every_write_back() {
    let db = TestDb::new("org-roots");
    tree(&db);
    db.job("j1", "completed", None);
    db.conn
        .execute_batch("CREATE TEMP TRIGGER null_c AFTER UPDATE ON jobs BEGIN UPDATE groups SET parent_id = NULL WHERE id = 'c'; END;")
        .unwrap();
    let fired = |r: Result<String, ToolError>, what: &str| {
        assert!(
            matches!(&r, Err(ToolError::App(e)) if e.to_string().contains("the set of projects changed")),
            "[ctl:org_root_set] {what}: {r:?}"
        );
        assert_eq!((parent_of(&db, "c"), rows(&db)), (Some("q".into()), 0), "[ctl:org_root_set] {what}: rolled back");
    };
    fired(run_move_jobs(&db.conn, &moving(&["j1"], Some(Some("a")))).map(|_| String::new()), "move_jobs");
    assert_eq!(group_of(&db.conn, "j1"), None);
    // `groups` updates: the trigger nulls `c`'s parent after the rename or the re-parent of `a1`.
    db.conn
        .execute_batch(
            "DROP TRIGGER null_c; CREATE TEMP TRIGGER null_c AFTER UPDATE OF name, parent_id ON groups WHEN NEW.id = 'a1'
                 BEGIN UPDATE groups SET parent_id = NULL WHERE id = 'c'; END;",
        )
        .unwrap();
    fired(run_rename_group(&db.conn, &RenameGroupArgs { group_id: "a1".into(), name: "x".into() }).map(|_| String::new()), "rename_group");
    assert_eq!(name_of(&db, "a1"), "03 TS");
    fired(run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "b".into() }).map(|_| String::new()), "move_group");
    assert_eq!(parent_of(&db, "a1"), Some("a".into()));
}

/// The root-set post-condition holds for a policy refusal's transaction too (verifier LOW-1 on A1+A2:
/// "every write transaction", the refusal's one `refused` row included): a seam that nulls a group's
/// parent when the refusal's row is inserted (a TEMP TRIGGER on `mcp_audit`) → an internal error,
/// the row and the change rolled back. Each of the four refusal sites: `move_jobs` across projects,
/// `rename_group` of a project, `move_group` of a project and across projects. NEGATIVE CONTROL
/// (`ctl:org_root_set_refusal`): drop `check_roots_unchanged` from `refuse_with_row` → each refusal
/// commits its row and `c` becomes a project → red.
#[test]
fn a_changed_set_of_projects_rolls_a_refusal_back_too() {
    let db = TestDb::new("org-roots-refusal");
    tree(&db);
    db.job("j1", "completed", None);
    file(&db, "j1", Some("a"));
    db.conn
        .execute_batch("CREATE TEMP TRIGGER null_c AFTER INSERT ON mcp_audit BEGIN UPDATE groups SET parent_id = NULL WHERE id = 'c'; END;")
        .unwrap();
    let fired = |r: Result<String, ToolError>, what: &str| {
        assert!(
            matches!(&r, Err(ToolError::App(e)) if e.to_string().contains("the set of projects changed")),
            "[ctl:org_root_set_refusal] {what}: {r:?}"
        );
        assert_eq!((parent_of(&db, "c"), rows(&db)), (Some("q".into()), 0), "[ctl:org_root_set_refusal] {what}: rolled back");
    };
    fired(run_move_jobs(&db.conn, &moving(&["j1"], Some(Some("c")))).map(|_| String::new()), "move_jobs across projects");
    fired(run_rename_group(&db.conn, &RenameGroupArgs { group_id: "p".into(), name: "x".into() }).map(|_| String::new()), "rename a project");
    fired(run_move_group(&db.conn, &MoveGroupArgs { group_id: "q".into(), new_parent_id: "a".into() }).map(|_| String::new()), "move a project");
    fired(run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "c".into() }).map(|_| String::new()), "move across projects");
    assert_eq!((group_of(&db.conn, "j1"), name_of(&db, "p"), parent_of(&db, "a1")), (Some("a".into()), "Сультони".to_string(), Some("a".into())));
}

/// Each change writes its row in its own transaction (items 7, 8): an audit insert that fails (a
/// refusing TEMP TRIGGER) rolls back the move, the rename and the re-parent too. NEGATIVE CONTROL
/// (`ctl:org_row_in_tx`): ignore the change rows' audit result (`let _ = append_audit_conn(…)`) →
/// the change survives without its row → red.
#[test]
fn a_failed_audit_row_rolls_the_change_back() {
    let db = TestDb::new("org-row-tx");
    tree(&db);
    db.job("j1", "completed", None);
    db.conn
        .execute_batch("CREATE TEMP TRIGGER refuse_audit BEFORE INSERT ON mcp_audit BEGIN SELECT RAISE(ABORT, 'audit refused'); END;")
        .unwrap();
    let refused = |r: Result<String, ToolError>, what: &str| {
        assert!(matches!(&r, Err(e) if e.to_string().contains("audit refused")), "[ctl:org_row_in_tx] {what}: {r:?}");
    };
    refused(run_move_jobs(&db.conn, &moving(&["j1"], Some(Some("a")))).map(|_| String::new()), "move_jobs");
    refused(run_rename_group(&db.conn, &RenameGroupArgs { group_id: "a1".into(), name: "x".into() }).map(|_| String::new()), "rename_group");
    refused(run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "b".into() }).map(|_| String::new()), "move_group");
    assert_eq!(
        (group_of(&db.conn, "j1"), name_of(&db, "a1"), parent_of(&db, "a1")),
        (None, "03 TS".to_string(), Some("a".into())),
        "[ctl:org_row_in_tx] a change committed without its row"
    );
}

// ----- the unchanged outcomes (ADR-030 U4 carried LOW C) -----

/// An `unchanged` answer carries the same identifying fields as the change it would have been: the
/// destination of `move_jobs` (its id, path, cut flag and sub-group count, as `moved` gives them), the
/// group's path of `rename_group` (as `renamed`), the project and path of `move_group` (as `moved`; no
/// `previous_parent_id`, which would repeat `parent_id`). Still no row. NEGATIVE CONTROLS
/// (`ctl:unchanged_fields`): serve an empty `path` (or `project_id`) in either `Unchanged` → red.
#[test]
fn unchanged_results_name_what_they_left_as_the_changes_do() {
    let db = TestDb::new("org-unchanged-fields");
    tree(&db);
    db.job("j1", "completed", None);
    db.job("j2", "completed", None);
    file(&db, "j2", Some("a"));
    let MoveJobsResult::Moved { destination: moved_to, .. } = run_move_jobs(&db.conn, &moving(&["j1"], Some(Some("a")))).unwrap() else {
        panic!("a move")
    };
    let r = run_move_jobs(&db.conn, &moving(&["j1", "j2"], Some(Some("a")))).unwrap();
    let MoveJobsResult::Unchanged { destination, unchanged } = r else { panic!("{r:?}") };
    assert_eq!((destination, unchanged), (moved_to, vec!["j1".to_string(), "j2".to_string()]), "[ctl:unchanged_fields] move_jobs");

    let r = run_rename_group(&db.conn, &RenameGroupArgs { group_id: "a1".into(), name: " 03 TS ".into() }).unwrap();
    assert_eq!(
        r,
        RenameGroupResult::Unchanged { group_id: "a1".into(), name: "03 TS".into(), path: "Сультони › Етап 4 › 03 TS".into(), path_truncated: false },
        "[ctl:unchanged_fields] rename_group"
    );
    let r = run_move_group(&db.conn, &MoveGroupArgs { group_id: "a1".into(), new_parent_id: "a".into() }).unwrap();
    assert_eq!(
        r,
        MoveGroupResult::Unchanged {
            group_id: "a1".into(),
            parent_id: "a".into(),
            project_id: "p".into(),
            path: "Сультони › Етап 4 › 03 TS".into(),
            path_truncated: false
        },
        "[ctl:unchanged_fields] move_group"
    );
    assert_eq!(rows(&db), 1, "only the one move wrote a row");
}
