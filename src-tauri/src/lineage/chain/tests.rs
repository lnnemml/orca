//! Tests for the job card's two read commands (ADR-031 §8, unit L4 Part A): the hop cap, the visited
//! set, the deleted-source / molecule / SMILES ends, the Unrecorded and None jobs, the unknown id,
//! and the derived list. Chains are built through the real writer (`create_job_with_source_conn`),
//! so a ref is a real canonical ref and a `source_job_id` is the one the insert computes; the states
//! the writers cannot reach (a cycle, a dangling id) are written by SQL, as corrupt data would be.

use super::{get_source_chain_conn, list_derived_jobs_conn, ChainEnd, MAX_HOPS};
use crate::commands::jobs::{create_job_conn, create_job_with_source_conn, delete_job_conn};
use crate::error::AppError;
use crate::lineage::{LineageRef, SourceStamp};
use crate::mcp::test_db::TestDb;
use crate::models::job::JobStatus;

/// A job with no source (None), titled `title`.
fn none_job(db: &TestDb, title: &str) -> String {
    create_job_conn(&db.conn, title, "! SP\n", None, None).unwrap().id
}

/// A job Recorded as seeded from `source_ref` (a canonical ref), titled `title`.
fn derived(db: &TestDb, title: &str, source_ref: &str) -> String {
    let r = LineageRef::parse_canonical(source_ref).unwrap();
    let stamp = SourceStamp::recorded(&r).unwrap();
    create_job_with_source_conn(&db.conn, title, "! SP\n", None, None, &stamp).unwrap().id
}

/// `n` more jobs, each derived from the previous one's `/goat:0` frame, on top of `root`;
/// returns every id, root first.
fn chain_of(db: &TestDb, root: String, n: usize) -> Vec<String> {
    let mut ids = vec![root];
    for i in 0..n {
        let prev = ids.last().unwrap().clone();
        ids.push(derived(db, &format!("hop {}", i + 1), &format!("job:{prev}/goat:0")));
    }
    ids
}

fn ids(chain: &super::SourceChain) -> Vec<&str> {
    chain.elements.iter().map(|e| e.id.as_str()).collect()
}

// ───────────────────────────── get_source_chain ─────────────────────────────

/// A None job is a chain of itself, ending at the root, with no ref and no note.
#[test]
fn a_none_job_is_a_chain_of_itself() {
    let db = TestDb::new("chain-none");
    let id = none_job(&db, "plain");
    let c = get_source_chain_conn(&db.conn, &id).unwrap();
    assert_eq!(ids(&c), [id.as_str()]);
    assert_eq!(c.end, ChainEnd::Root);
    let e = &c.elements[0];
    assert_eq!((e.title.as_str(), e.status, e.source_ref.as_deref(), e.source_note.as_deref()), ("plain", JobStatus::Draft, None, None));
}

/// An Unrecorded job keeps its reason on the element, and the walk ends at the root: it names no
/// source job, so nothing is followed and nothing is invented.
#[test]
fn an_unrecorded_job_carries_its_note_and_ends_at_the_root() {
    let db = TestDb::new("chain-unrec");
    let id = create_job_with_source_conn(&db.conn, "edited", "! SP\n", None, None, &SourceStamp::unrecorded("the edit moved atom 3")).unwrap().id;
    let c = get_source_chain_conn(&db.conn, &id).unwrap();
    assert_eq!(ids(&c), [id.as_str()]);
    assert_eq!(c.end, ChainEnd::Root);
    assert_eq!(c.elements[0].source_ref, None);
    assert_eq!(c.elements[0].source_note.as_deref(), Some("the edit moved atom 3"));
}

/// A three-job chain comes back newest last, each element with the ref it was seeded from (the
/// previous element's frame), and ends at the oldest job's root. The ref text is exactly what is
/// stored, mode and scan forms included.
#[test]
fn a_chain_is_newest_last_with_each_jobs_stored_ref() {
    let db = TestDb::new("chain-3");
    let a = none_job(&db, "GOAT");
    let b = derived(&db, "OptTS", &format!("job:{a}/goat:0"));
    let c = derived(&db, "refine", &format!("job:{b}/mode:6:+0.3"));
    let chain = get_source_chain_conn(&db.conn, &c).unwrap();
    assert_eq!(ids(&chain), [a.as_str(), b.as_str(), c.as_str()]);
    assert_eq!(chain.end, ChainEnd::Root);
    let refs: Vec<_> = chain.elements.iter().map(|e| e.source_ref.as_deref()).collect();
    assert_eq!(refs, [None, Some(format!("job:{a}/goat:0").as_str()), Some(format!("job:{b}/mode:6:+0.3").as_str())]);
    // Asked from the middle, the chain stops there: the chain of a job is its ancestors, not its children.
    assert_eq!(ids(&get_source_chain_conn(&db.conn, &b).unwrap()), [a.as_str(), b.as_str()]);
}

/// A molecule ref and a SMILES ref have no source job: the chain ends with the ref as stored.
#[test]
fn a_molecule_or_smiles_source_ends_the_chain_with_its_ref() {
    let db = TestDb::new("chain-mol");
    for text in ["molecule:m-7", "smiles:F/C=C/F"] {
        let id = derived(&db, "from a molecule", text);
        let c = get_source_chain_conn(&db.conn, &id).unwrap();
        assert_eq!(ids(&c), [id.as_str()]);
        assert_eq!(c.end, ChainEnd::Ref { source_ref: text.to_string() }, "{text}");
        assert_eq!(c.elements[0].source_ref.as_deref(), Some(text));
    }
    // A job derived from that job still reaches the molecule end, through one hop.
    let first = derived(&db, "from smiles", "smiles:C#N");
    let second = derived(&db, "child", &format!("job:{first}"));
    let c = get_source_chain_conn(&db.conn, &second).unwrap();
    assert_eq!(ids(&c), [first.as_str(), second.as_str()]);
    assert_eq!(c.end, ChainEnd::Ref { source_ref: "smiles:C#N".into() });
}

/// A deleted source: the child keeps its ref and loses the id (§6); the chain is the child alone and
/// ends with that ref as text — the deleted job is not guessed back. Mid-chain, the oldest surviving
/// element's ref is the end.
#[test]
fn a_deleted_source_ends_the_chain_with_the_stored_ref() {
    let db = TestDb::new("chain-deleted");
    let ids3 = chain_of(&db, none_job(&db, "root"), 2);
    let (a, b, c) = (&ids3[0], &ids3[1], &ids3[2]);
    delete_job_conn(&db.conn, a).unwrap();
    let chain = get_source_chain_conn(&db.conn, c).unwrap();
    assert_eq!(ids(&chain), [b.as_str(), c.as_str()]);
    assert_eq!(chain.end, ChainEnd::Ref { source_ref: format!("job:{a}/goat:0") });
    // And the direct child of a deleted job: the chain is the job alone.
    delete_job_conn(&db.conn, c).unwrap();
    let chain = get_source_chain_conn(&db.conn, b).unwrap();
    assert_eq!(ids(&chain), [b.as_str()]);
    assert_eq!(chain.end, ChainEnd::Ref { source_ref: format!("job:{a}/goat:0") });
}

/// A `source_job_id` whose row is gone with the FK off (a delete path that forgot §6, which the
/// enforced FK would have refused) ends like a deleted source: the stored ref, nothing guessed.
#[test]
fn a_dangling_source_job_id_ends_with_the_stored_ref() {
    let db = TestDb::new("chain-dangling");
    let a = none_job(&db, "root");
    let b = derived(&db, "child", &format!("job:{a}/scan:2"));
    db.conn.pragma_update(None, "foreign_keys", false).unwrap();
    db.conn.execute("DELETE FROM jobs WHERE id = ?1", [&a]).unwrap();
    let c = get_source_chain_conn(&db.conn, &b).unwrap();
    assert_eq!(ids(&c), [b.as_str()]);
    assert_eq!(c.end, ChainEnd::Ref { source_ref: format!("job:{a}/scan:2") });
}

/// The hop cap. A chain of 40 jobs is cut after exactly [`MAX_HOPS`] hops: `MAX_HOPS + 1` elements,
/// newest last, ending `Capped` — the shown part is the newest part, and it says it is not the
/// whole. A chain of exactly `MAX_HOPS + 1` jobs is whole and ends at its root, not `Capped`.
/// NEGATIVE CONTROL (`ctl:cap`): drop the `elements.len() >= MAX_HOPS` break in
/// `get_source_chain_conn` → the 40-job walk returns 40 elements, ends `Root`, and this is red.
#[test]
fn the_walk_is_capped_at_32_hops_and_says_so() {
    let db = TestDb::new("chain-cap");
    let all = chain_of(&db, none_job(&db, "root"), 39);
    assert_eq!(all.len(), 40);
    let tip = all.last().unwrap();
    let c = get_source_chain_conn(&db.conn, tip).unwrap();
    assert_eq!(c.elements.len(), MAX_HOPS + 1, "[ctl:cap]");
    assert_eq!(c.end, ChainEnd::Capped, "[ctl:cap]");
    assert_eq!(c.elements.last().unwrap().id, *tip, "newest last");
    assert_eq!(c.elements[0].id, all[40 - 1 - MAX_HOPS], "the oldest shown is 32 hops up");
    // Exactly at the cap: 33 jobs, the walk follows 32 hops and reaches the root.
    let whole = get_source_chain_conn(&db.conn, &all[MAX_HOPS]).unwrap();
    assert_eq!(whole.elements.len(), MAX_HOPS + 1);
    assert_eq!(whole.end, ChainEnd::Root);
    assert_eq!(whole.elements[0].id, all[0]);
}

/// A cycle is data the CHECKs and the FK do not forbid (`source_job_id = id` satisfies both): a
/// self-reference and a two-job loop. The walk terminates, once per job, and says `Cycle`.
/// NEGATIVE CONTROL (`ctl:visited`): drop the `visited.contains` break → the self-loop walks to the
/// cap and ends `Capped` with 33 copies of one job; this is red.
#[test]
fn a_cycle_in_the_data_terminates_and_is_named() {
    let db = TestDb::new("chain-cycle");
    // The schema allows it.
    let a = none_job(&db, "a");
    db.conn.execute("UPDATE jobs SET source_ref = ?1, source_job_id = ?2 WHERE id = ?2", rusqlite::params![format!("job:{a}"), a]).unwrap();
    let c = get_source_chain_conn(&db.conn, &a).unwrap();
    assert_eq!(ids(&c), [a.as_str()], "[ctl:visited]");
    assert_eq!(c.end, ChainEnd::Cycle { job_id: a.clone() }, "[ctl:visited]");

    // a -> b -> a, asked from a third job c seeded from b.
    let (x, y) = (none_job(&db, "x"), none_job(&db, "y"));
    db.conn.execute("UPDATE jobs SET source_ref = ?1, source_job_id = ?2 WHERE id = ?3", rusqlite::params![format!("job:{y}"), y, x]).unwrap();
    db.conn.execute("UPDATE jobs SET source_ref = ?1, source_job_id = ?2 WHERE id = ?3", rusqlite::params![format!("job:{x}"), x, y]).unwrap();
    let z = derived(&db, "z", &format!("job:{y}"));
    let c = get_source_chain_conn(&db.conn, &z).unwrap();
    assert_eq!(ids(&c), [x.as_str(), y.as_str(), z.as_str()], "each job once, newest last");
    assert_eq!(c.end, ChainEnd::Cycle { job_id: y.clone() }, "x points back at y, already visited");
}

/// An unknown id is `NotFound`, for both commands, and nothing is written by either (a read).
#[test]
fn an_unknown_job_is_not_found_and_the_reads_write_nothing() {
    let db = TestDb::new("chain-unknown");
    assert!(matches!(get_source_chain_conn(&db.conn, "nope"), Err(AppError::NotFound(_))));
    assert!(matches!(list_derived_jobs_conn(&db.conn, "nope"), Err(AppError::NotFound(_))));
    let a = none_job(&db, "a");
    let b = derived(&db, "b", &format!("job:{a}/scan:0"));
    let before = db.conn.total_changes();
    get_source_chain_conn(&db.conn, &b).unwrap();
    list_derived_jobs_conn(&db.conn, &a).unwrap();
    assert_eq!(db.conn.total_changes(), before, "a read command writes no row");
}

// ───────────────────────────── list_derived_jobs ─────────────────────────────

/// The children of a job, oldest first, each with its id, title, status and stored ref: a scan point,
/// a mode child and a GOAT member from the same job. A job seeded from another job, an Unrecorded job,
/// and a job whose source was deleted are not its children. A job with none has an empty list.
#[test]
fn the_derived_jobs_are_the_children_by_source_job_id() {
    let db = TestDb::new("derived");
    let a = none_job(&db, "source");
    let other = none_job(&db, "other");
    let k1 = derived(&db, "scan point 4", &format!("job:{a}/scan:3"));
    let k2 = derived(&db, "mode +", &format!("job:{a}/mode:6:+0.3"));
    let k3 = derived(&db, "member", &format!("job:{a}/goat:0"));
    derived(&db, "not mine", &format!("job:{other}/scan:0"));
    create_job_with_source_conn(&db.conn, "unrecorded", "! SP\n", None, None, &SourceStamp::unrecorded("edited")).unwrap();
    // The order is the creation time, then the id: pin it explicitly (the clock is per second).
    for (i, id) in [&k3, &k1, &k2].iter().enumerate() {
        db.conn.execute("UPDATE jobs SET created_at = ?1 WHERE id = ?2", rusqlite::params![format!("2026-12-11 10:00:0{i}"), id]).unwrap();
    }
    let kids = list_derived_jobs_conn(&db.conn, &a).unwrap();
    let got: Vec<_> = kids.iter().map(|k| (k.id.as_str(), k.title.as_str(), k.status, k.source_ref.as_deref())).collect();
    assert_eq!(
        got,
        [
            (k3.as_str(), "member", JobStatus::Draft, Some(format!("job:{a}/goat:0").as_str())),
            (k1.as_str(), "scan point 4", JobStatus::Draft, Some(format!("job:{a}/scan:3").as_str())),
            (k2.as_str(), "mode +", JobStatus::Draft, Some(format!("job:{a}/mode:6:+0.3").as_str())),
        ]
    );
    assert!(list_derived_jobs_conn(&db.conn, &k1).unwrap().is_empty());
    // A deleted source's child is no longer anyone's child: it loses the id (§6).
    delete_job_conn(&db.conn, &a).unwrap();
    assert!(list_derived_jobs_conn(&db.conn, &other).unwrap().len() == 1);
}

/// The query runs on `idx_jobs_source_job` (§8: "on the index"), not a table scan.
/// NEGATIVE CONTROL (`ctl:index`): the same query on `source_note` — a column with no index — plans
/// a `SCAN`, so the assertion that distinguishes the two plans is not vacuous.
#[test]
fn the_derived_query_uses_the_source_job_index() {
    let db = TestDb::new("derived-plan");
    let plan = |col: &str| -> String {
        let mut stmt = db.conn.prepare(&format!("EXPLAIN QUERY PLAN SELECT id FROM jobs WHERE {col} = ?1 ORDER BY created_at, id")).unwrap();
        let rows: Vec<String> = stmt.query_map(["x"], |r| r.get::<_, String>(3)).unwrap().map(|r| r.unwrap()).collect();
        rows.join(" | ")
    };
    let indexed = plan("source_job_id");
    assert!(indexed.contains("idx_jobs_source_job"), "{indexed}");
    let unindexed = plan("source_note");
    assert!(!unindexed.contains("idx_jobs_source_job") && unindexed.contains("SCAN"), "[ctl:index] {unindexed}");
    // The production SQL is the one planned above.
    let src = include_str!("../chain.rs");
    assert!(src.contains("FROM jobs WHERE source_job_id = ?1 ORDER BY created_at, id"));
}
