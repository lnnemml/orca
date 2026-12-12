//! The organization writes (ADR-027, B7 amendment, items 1–8; ADR-030 §7; unit U4 A2):
//! `move_jobs`, `rename_group` and `move_group`. Organization is metadata (ADR-019 Decision 0): these
//! cores write no coordinates, charge or multiplicity, spend nothing, need no grant, and **touch no
//! file** (domain rule #3) — each is a `groups` / `jobs.group_id` update through the app's own cores
//! (`commands::groups::move_job_conn`, `rename_group_conn`, `move_group_conn`).
//!
//! **Projects stay Anton's** (item 2). A project is a top-level group. `rename_group` and
//! `move_group` refuse a project; `move_group` takes a required, non-null new parent, so it cannot
//! make one; a job or group cannot change project in one call (F2). Every write transaction ends with
//! the **root-set post-condition** (`create_group::check_roots_unchanged`): the projects read at its
//! start are the projects just before its commit, else an internal error and a rollback.
//!
//! **Three kinds of "no"** (items 4, 8):
//! - an **argument error** (a bound, an unknown id, `move_group`'s cycle): a tool error
//!   ([`ToolError::Refused`]), the transaction rolled back, no row;
//! - a **policy refusal** (a project renamed or moved, a move across projects): a successful result
//!   `{outcome: "refused", reasons}` whose transaction commits **one** `refused` audit row (`job_id`
//!   NULL, `args` the whole call) and nothing else — Anton sees in the audit view that the agent tried;
//! - an **internal error** (a corrupt hierarchy, a failed post-condition, a core's error): a tool
//!   error, the transaction rolled back, no row.
//!
//! An `unchanged` outcome writes nothing. A change writes its audit row(s) in the change's own
//! transaction (F4: `move_jobs` one row per moved job), so a change without its row cannot commit.
//! The result is checked against [`RESULT_CAP_BYTES`] **before** the commit: an oversized result is
//! a rollback, never a committed change with no answer.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::Serialize;

use super::audit::{append_audit_conn, bounded_reasons, AuditDisposition, AuditEntry};
use super::create_group::{checked_name, check_roots_unchanged, root_ids_conn, AUDIT_NAME_MAX_BYTES};
use super::grant::begin_immediate;
use super::group_tree::GroupIndex;
use super::steps::McpReason;
use super::tools::groups::corrupt;
use super::tools::{clip, echo, within_cap, ToolError, RESULT_CAP_BYTES};
use crate::commands::groups::{list_groups_conn, move_group_conn, move_job_conn, rename_group_conn};
use crate::error::AppError;
use crate::models::group::Group;

/// The `tool` of each tool's rows.
pub const MOVE_JOBS: &str = "move_jobs";
pub const RENAME_GROUP: &str = "rename_group";
pub const MOVE_GROUP: &str = "move_group";

/// The most job ids one `move_jobs` call takes.
pub const MOVE_JOBS_MAX: usize = 100;
/// The longest id argument, in bytes (a v4 UUID is 36).
pub const ID_MAX_BYTES: usize = 64;
/// The missing-id refusal names at most this many ids...
pub const MISSING_SHOWN: usize = 5;
/// ...each cut to this many serialised bytes, so the message fits the 600-byte refusal cut.
pub const MISSING_ID_ECHO_BYTES: usize = 40;

/// A database error inside a core: an internal error (the transaction rolls back when dropped).
fn db<T>(r: rusqlite::Result<T>) -> Result<T, ToolError> {
    r.map_err(|e| ToolError::App(AppError::from(e)))
}

fn internal(message: String) -> ToolError {
    ToolError::App(AppError::Internal(message))
}

/// An id argument's bounds: 1–[`ID_MAX_BYTES`] bytes.
fn check_id(arg: &str, id: &str) -> Result<(), ToolError> {
    if id.is_empty() {
        return Err(ToolError::refused(format!("`{arg}` is empty")));
    }
    if id.len() > ID_MAX_BYTES {
        return Err(ToolError::refused(format!("`{arg}` is {} bytes; at most {ID_MAX_BYTES}", id.len())));
    }
    Ok(())
}

/// The group tree inside the transaction.
fn groups_in(tx: &Connection) -> Result<Vec<Group>, ToolError> {
    list_groups_conn(tx).map_err(ToolError::App)
}

/// A policy refusal (items 2, 4, F2): one `refused` row, committed alone — under the root-set
/// post-condition like every write transaction (`roots` = the projects read at its start).
fn refuse_with_row(
    tx: Transaction<'_>,
    roots: &BTreeSet<String>,
    tool: &str,
    args: &str,
    reasons: Vec<McpReason>,
) -> Result<Vec<McpReason>, ToolError> {
    append_audit_conn(
        &tx,
        &AuditEntry { tool, args, disposition: Some(AuditDisposition::Refused), reasons: &reasons, job_id: None, grant_id: None },
    )?;
    check_roots_unchanged(&tx, roots)?;
    db(tx.commit())?;
    Ok(reasons)
}

/// A policy refusal's reasons in a result: at most 20, each cut, the rest counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub reasons: Vec<McpReason>,
    pub reasons_count: usize,
}

impl Refusal {
    fn of(reasons: &[McpReason]) -> Refusal {
        Refusal { reasons: bounded_reasons(reasons), reasons_count: reasons.len() }
    }
}

/// The project rule's reason (F2).
fn project_reason(what: &str, from_project: &str, to_project: &str) -> McpReason {
    McpReason {
        row: "project".into(),
        message: format!("{what} is in project {from_project}; the destination is in {to_project}"),
    }
}

/// A project refused by `rename_group` / `move_group` (item 2).
fn is_a_project_reason(group_id: &str) -> McpReason {
    McpReason { row: "project".into(), message: format!("{} is a project; projects are Anton's", echo(group_id)) }
}

// ----- move_jobs (item 4) -----

/// `move_jobs`' arguments. `group_id` is `None` when the key was omitted (refused: never "ungroup"),
/// `Some(None)` for an explicit `null` (no group), `Some(Some(id))` for a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveJobsArgs {
    pub job_ids: Vec<String>,
    pub group_id: Option<Option<String>>,
}

/// One moved job and the group it left (its undo by hand).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MovedJob {
    pub job_id: String,
    pub from_group_id: Option<String>,
}

/// The destination as the result names it: null fields for `null` (no group).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Destination {
    pub group_id: Option<String>,
    pub group_path: Option<String>,
    pub group_path_truncated: bool,
    /// The destination's direct sub-groups (ADR-030 §2.4's warning as a number): the jobs sit beside
    /// them, not in them.
    pub group_subgroup_count: Option<usize>,
}

/// What `move_jobs` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum MoveJobsResult {
    /// At least one job moved; `moved` in argument order, `unchanged` the jobs already there.
    Moved {
        #[serde(flatten)]
        destination: Destination,
        moved: Vec<MovedJob>,
        unchanged: Vec<String>,
    },
    /// Every job was already there: nothing written.
    Unchanged {
        #[serde(flatten)]
        destination: Destination,
        unchanged: Vec<String>,
    },
    /// A move across projects (F2): one `refused` row, no job moved.
    Refused(Refusal),
}

/// The whole call as the refused row's `args`: each id cut to its bound (100 × 67 + 80 characters at
/// most, under the column's 8,192).
pub fn move_jobs_audit_args(args: &MoveJobsArgs) -> String {
    let ids: Vec<String> = args.job_ids.iter().map(|id| clip(id, ID_MAX_BYTES).0).collect();
    let group = args.group_id.as_ref().and_then(|g| g.as_deref()).map(|g| clip(g, ID_MAX_BYTES).0);
    serde_json::json!({ "job_ids": ids, "group_id": group }).to_string()
}

/// The bounds, refused before anything is read (no row). On success, the destination.
fn check_move_jobs(args: &MoveJobsArgs) -> Result<Option<String>, ToolError> {
    let n = args.job_ids.len();
    if n == 0 {
        return Err(ToolError::refused("`job_ids` is empty"));
    }
    if n > MOVE_JOBS_MAX {
        return Err(ToolError::refused(format!("`job_ids` holds {n} ids; at most {MOVE_JOBS_MAX}")));
    }
    let mut seen = HashSet::new();
    for id in &args.job_ids {
        if id.is_empty() {
            return Err(ToolError::refused("`job_ids` holds an empty id"));
        }
        if id.len() > ID_MAX_BYTES {
            return Err(ToolError::refused(format!("`job_ids` holds an id of {} bytes; at most {ID_MAX_BYTES}", id.len())));
        }
        if !seen.insert(id.as_str()) {
            return Err(ToolError::refused(format!("`job_ids` names {} twice", clip(id, MISSING_ID_ECHO_BYTES).0)));
        }
    }
    let Some(group) = &args.group_id else {
        return Err(ToolError::refused(
            "`group_id` must be given: a group id from list_groups, or null to take the jobs out of every group",
        ));
    };
    if let Some(g) = group {
        check_id("group_id", g)?;
    }
    Ok(group.clone())
}

/// The missing-id refusal (item 4 (b)): the count first, then at most [`MISSING_SHOWN`] ids, each
/// cut to [`MISSING_ID_ECHO_BYTES`].
pub fn missing_jobs_message(missing: &[&str]) -> String {
    let shown: Vec<String> = missing.iter().take(MISSING_SHOWN).map(|id| clip(id, MISSING_ID_ECHO_BYTES).0).collect();
    let noun = if missing.len() == 1 { "job id does" } else { "job ids do" };
    let mut message = format!("{} {noun} not exist: {}", missing.len(), shown.join(", "));
    if missing.len() > MISSING_SHOWN {
        message.push_str(&format!(" and {} more", missing.len() - MISSING_SHOWN));
    }
    message + "; no job was moved"
}

/// `move_jobs`: (a)–(f) of item 4 in one `BEGIN IMMEDIATE` transaction, all or nothing.
pub fn run_move_jobs(conn: &Connection, args: &MoveJobsArgs) -> Result<MoveJobsResult, ToolError> {
    let target = check_move_jobs(args)?;
    let target = target.as_deref();
    let tx = begin_immediate(conn)?;
    let roots = root_ids_conn(&tx)?;
    let groups = groups_in(&tx)?;
    let index = GroupIndex::new(&groups);

    // (a) The destination exists; its project and its place.
    let destination = match target {
        None => (Destination { group_id: None, group_path: None, group_path_truncated: false, group_subgroup_count: None }, None),
        Some(g) => {
            let Some(at) = index.position(g) else {
                return Err(ToolError::refused(format!("group {} does not exist; no job was moved", echo(g))));
            };
            let chain = index.chain_at(at).map_err(corrupt)?;
            let (path, cut) = index.path_text(&chain);
            let place = Destination {
                group_id: Some(g.to_string()),
                group_path: Some(path),
                group_path_truncated: cut,
                group_subgroup_count: Some(index.child_count(g)),
            };
            (place, Some(index.project_id(&chain).to_string()))
        }
    };
    let (destination, target_project) = destination;

    // (b) Every job exists: its current group.
    let mut current: Vec<Option<String>> = Vec::with_capacity(args.job_ids.len());
    let mut missing: Vec<&str> = Vec::new();
    for id in &args.job_ids {
        let row: Option<Option<String>> =
            db(tx.query_row("SELECT group_id FROM jobs WHERE id = ?1", [id], |r| r.get(0)).optional())?;
        match row {
            Some(group) => current.push(group),
            None => missing.push(id),
        }
    }
    if !missing.is_empty() {
        return Err(ToolError::refused(missing_jobs_message(&missing)));
    }

    // (c) F2: a job filed in one project does not go to another in one call (F1: any origin).
    if let Some(to_project) = &target_project {
        let mut reasons = Vec::new();
        for (id, group) in args.job_ids.iter().zip(&current) {
            let Some(group) = group else { continue };
            let from_project = index.project_id(&index.chain(group).map_err(corrupt)?).to_string();
            if &from_project != to_project {
                reasons.push(project_reason(id, &from_project, to_project));
            }
        }
        if !reasons.is_empty() {
            let reasons = refuse_with_row(tx, &roots, MOVE_JOBS, &move_jobs_audit_args(args), reasons)?;
            return Ok(MoveJobsResult::Refused(Refusal::of(&reasons)));
        }
    }

    // (d) Each job not already there: the app's move and its row (F4).
    let mut moved = Vec::new();
    let mut unchanged = Vec::new();
    for (id, from) in args.job_ids.iter().zip(current) {
        if from.as_deref() == target {
            unchanged.push(id.clone());
            continue;
        }
        move_job_conn(&tx, id, target).map_err(ToolError::App)?;
        let row_args = serde_json::json!({
            "job_id": clip(id, ID_MAX_BYTES).0,
            "group_id": target.map(|g| clip(g, ID_MAX_BYTES).0),
            "call_job_count": args.job_ids.len(),
        })
        .to_string();
        let reasons = [McpReason {
            row: "moved".into(),
            message: format!("from {} to {}", from.as_deref().unwrap_or("none"), target.unwrap_or("none")),
        }];
        append_audit_conn(
            &tx,
            &AuditEntry { tool: MOVE_JOBS, args: &row_args, disposition: None, reasons: &reasons, job_id: Some(id), grant_id: None },
        )?;
        moved.push(MovedJob { job_id: id.clone(), from_group_id: from });
    }
    if moved.is_empty() {
        // Nothing was written; dropping the transaction ends it.
        return Ok(MoveJobsResult::Unchanged { destination, unchanged });
    }

    // (e) The post-conditions: every named job is in the destination (a skipped or misdirected move
    // fails here); the projects are unchanged; the answer fits.
    for id in &args.job_ids {
        let stored: Option<String> = db(tx.query_row("SELECT group_id FROM jobs WHERE id = ?1", [id], |r| r.get(0)))?;
        if stored.as_deref() != target {
            return Err(internal(format!(
                "move_jobs: job {} is in group {} after the move, not {}; nothing was moved",
                echo(id),
                stored.as_deref().unwrap_or("none"),
                target.unwrap_or("none")
            )));
        }
    }
    check_roots_unchanged(&tx, &roots)?;
    let result = within_cap(MoveJobsResult::Moved { destination, moved, unchanged }, RESULT_CAP_BYTES)?;
    // (f)
    db(tx.commit())?;
    Ok(result)
}

// ----- rename_group (item 5) -----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameGroupArgs {
    pub group_id: String,
    pub name: String,
}

/// What `rename_group` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RenameGroupResult {
    /// The group as stored after the rename.
    Renamed { group_id: String, name: String, path: String, path_truncated: bool },
    /// The trimmed name is the stored one: nothing written. The same identifying fields as `renamed`
    /// (ADR-030 U4 carried LOW C).
    Unchanged { group_id: String, name: String, path: String, path_truncated: bool },
    /// A project (item 2): one `refused` row.
    Refused(Refusal),
}

/// `rename_group`: one transaction (item 5).
pub fn run_rename_group(conn: &Connection, args: &RenameGroupArgs) -> Result<RenameGroupResult, ToolError> {
    check_id("group_id", &args.group_id)?;
    let name = checked_name(&args.name)?;
    let id = args.group_id.as_str();
    let tx = begin_immediate(conn)?;
    let roots = root_ids_conn(&tx)?;
    let stored: Option<(String, Option<String>)> =
        db(tx.query_row("SELECT name, parent_id FROM groups WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional())?;
    let Some((previous, parent)) = stored else {
        return Err(ToolError::refused(format!("group {} does not exist", echo(id))));
    };
    if parent.is_none() {
        let call = serde_json::json!({ "group_id": clip(id, ID_MAX_BYTES).0, "name": clip(&args.name, AUDIT_NAME_MAX_BYTES).0 });
        let reasons = refuse_with_row(tx, &roots, RENAME_GROUP, &call.to_string(), vec![is_a_project_reason(id)])?;
        return Ok(RenameGroupResult::Refused(Refusal::of(&reasons)));
    }
    if previous == name {
        // Nothing to write; dropping the transaction ends it. The answer names the group as `renamed` does.
        let groups = groups_in(&tx)?;
        let index = GroupIndex::new(&groups);
        let (path, path_truncated) = index.path_text(&index.chain(id).map_err(corrupt)?);
        return within_cap(RenameGroupResult::Unchanged { group_id: id.to_string(), name, path, path_truncated }, RESULT_CAP_BYTES);
    }

    rename_group_conn(&tx, id, &name).map_err(ToolError::App)?;
    let row_args = serde_json::json!({
        "group_id": clip(id, ID_MAX_BYTES).0,
        "name": clip(&args.name, AUDIT_NAME_MAX_BYTES).0,
        "previous_name": clip(&previous, AUDIT_NAME_MAX_BYTES).0,
    })
    .to_string();
    let reasons = [McpReason { row: "group".into(), message: format!("renamed {id}") }];
    append_audit_conn(
        &tx,
        &AuditEntry { tool: RENAME_GROUP, args: &row_args, disposition: None, reasons: &reasons, job_id: None, grant_id: None },
    )?;

    // The post-conditions: the stored name is the trimmed argument; the projects are unchanged.
    let now: String = db(tx.query_row("SELECT name FROM groups WHERE id = ?1", [id], |r| r.get(0)))?;
    if now != name {
        return Err(internal(format!("rename_group: group {} is stored as another name than asked; nothing was renamed", echo(id))));
    }
    check_roots_unchanged(&tx, &roots)?;
    let groups = groups_in(&tx)?;
    let index = GroupIndex::new(&groups);
    let (path, path_truncated) = index.path_text(&index.chain(id).map_err(corrupt)?);
    let result = within_cap(RenameGroupResult::Renamed { group_id: id.to_string(), name, path, path_truncated }, RESULT_CAP_BYTES)?;
    db(tx.commit())?;
    Ok(result)
}

// ----- move_group (item 6) -----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveGroupArgs {
    pub group_id: String,
    pub new_parent_id: String,
}

/// What `move_group` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum MoveGroupResult {
    /// The group with its new parent and path.
    Moved { group_id: String, parent_id: String, previous_parent_id: String, project_id: String, path: String, path_truncated: bool },
    /// `new_parent_id` is already its parent: nothing written. The same identifying fields as `moved`
    /// (ADR-030 U4 carried LOW C); no `previous_parent_id`, which would repeat `parent_id`.
    Unchanged { group_id: String, parent_id: String, project_id: String, path: String, path_truncated: bool },
    /// A project, or a move across projects: one `refused` row.
    Refused(Refusal),
}

/// The refusal of a move under itself or its own sub-group: an argument error, decided here before
/// the app's core (whose own guard stays as a second line, but surfaces as an internal error).
pub const UNDER_ITSELF: &str = "a group cannot go under itself or its own sub-group";

/// `move_group`: one transaction (item 6).
pub fn run_move_group(conn: &Connection, args: &MoveGroupArgs) -> Result<MoveGroupResult, ToolError> {
    check_id("group_id", &args.group_id)?;
    check_id("new_parent_id", &args.new_parent_id)?;
    let (id, to) = (args.group_id.as_str(), args.new_parent_id.as_str());
    let call = serde_json::json!({ "group_id": clip(id, ID_MAX_BYTES).0, "new_parent_id": clip(to, ID_MAX_BYTES).0 }).to_string();
    let tx = begin_immediate(conn)?;
    let roots = root_ids_conn(&tx)?;
    let groups = groups_in(&tx)?;
    let index = GroupIndex::new(&groups);
    let (Some(at), Some(to_at)) = (index.position(id), index.position(to)) else {
        let unknown = if index.position(id).is_none() { id } else { to };
        return Err(ToolError::refused(format!("group {} does not exist", echo(unknown))));
    };
    let Some(previous_parent) = groups[at].parent_id.clone() else {
        let reasons = refuse_with_row(tx, &roots, MOVE_GROUP, &call, vec![is_a_project_reason(id)])?;
        return Ok(MoveGroupResult::Refused(Refusal::of(&reasons)));
    };
    let chain = index.chain_at(at).map_err(corrupt)?;
    let to_chain = index.chain_at(to_at).map_err(corrupt)?;
    let (project, to_project) = (index.project_id(&chain).to_string(), index.project_id(&to_chain).to_string());
    if project != to_project {
        let reasons = refuse_with_row(tx, &roots, MOVE_GROUP, &call, vec![project_reason(id, &project, &to_project)])?;
        return Ok(MoveGroupResult::Refused(Refusal::of(&reasons)));
    }
    // The cycle check (the bounded walk up from the new parent): the new parent is the group or lies
    // beneath it.
    // The moved group is named first (ADR-030 U4 carried LOW C: the agent read the target first).
    if to_chain.contains(&at) {
        return Err(ToolError::refused(format!("group {} cannot go under {}: {UNDER_ITSELF}", echo(id), echo(to))));
    }
    if previous_parent == to {
        let (path, path_truncated) = index.path_text(&chain);
        return within_cap(
            MoveGroupResult::Unchanged { group_id: id.to_string(), parent_id: previous_parent, project_id: project, path, path_truncated },
            RESULT_CAP_BYTES,
        );
    }

    move_group_conn(&tx, id, Some(to)).map_err(ToolError::App)?;
    let row_args = serde_json::json!({
        "group_id": clip(id, ID_MAX_BYTES).0,
        "new_parent_id": clip(to, ID_MAX_BYTES).0,
        "previous_parent_id": clip(&previous_parent, ID_MAX_BYTES).0,
    })
    .to_string();
    let reasons = [McpReason { row: "group".into(), message: format!("moved {id} from {previous_parent} to {to}") }];
    append_audit_conn(
        &tx,
        &AuditEntry { tool: MOVE_GROUP, args: &row_args, disposition: None, reasons: &reasons, job_id: None, grant_id: None },
    )?;

    // The post-conditions: the stored parent is the new one; a bounded walk from the group reaches a
    // project, the one it had before; the projects are unchanged.
    let after = groups_in(&tx)?;
    let index = GroupIndex::new(&after);
    let at = index.position(id).ok_or_else(|| internal(format!("move_group: group {} vanished; nothing was moved", echo(id))))?;
    if after[at].parent_id.as_deref() != Some(to) {
        return Err(internal(format!("move_group: group {} is not under {} after the move; nothing was moved", echo(id), echo(to))));
    }
    let chain = index.chain_at(at).map_err(corrupt)?;
    if index.project_id(&chain) != project {
        return Err(internal(format!("move_group: group {} left project {project}; nothing was moved", echo(id))));
    }
    check_roots_unchanged(&tx, &roots)?;
    let (path, path_truncated) = index.path_text(&chain);
    let result = within_cap(
        MoveGroupResult::Moved {
            group_id: id.to_string(),
            parent_id: to.to_string(),
            previous_parent_id: previous_parent,
            project_id: project,
            path,
            path_truncated,
        },
        RESULT_CAP_BYTES,
    )?;
    db(tx.commit())?;
    Ok(result)
}
