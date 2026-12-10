//! `create_group`'s core (ADR-027 decision 7; M3 amendment, items 1 and 3; unit M3b; the bounds and
//! the audit decided by Anton, 2026-11-21; B7 amendment, items 2 and 3). A group is metadata
//! (ADR-019): it spends nothing, so no grant is needed. **No filesystem.**
//!
//! **Projects are Anton's** (ADR-030 §1, §7): a project is a top-level group, and this tool never
//! makes one. `parent_id` is required — omitted, it is serde's "missing field" at the tool layer, an
//! argument error before anything is read — so a new group always goes under an existing one.
//!
//! **The order** ([`run_create_group`]):
//! 1. **The argument bounds**, refused with no row: `name` at most [`GROUP_NAME_MAX_CHARS`]
//!    characters (counted on the name as given) and not empty after trimming; `parent_id` not empty
//!    ([`PARENT_ID_EMPTY`]) and at most [`PARENT_ID_MAX_BYTES`].
//! 2. **One `BEGIN IMMEDIATE` transaction** ([`create_group_audited_conn`]): the project ids read
//!    first; the group insert through `commands::groups::create_group_conn` (the same core as the
//!    Groups panel; the name stored **trimmed**) and its audit row (NULL disposition, the new group's
//!    id in `reasons`); then the **root-set post-condition** (rule #9; B7 amendment, item 2): the
//!    project ids read again equal the first read, else an internal error and the transaction rolls
//!    back — no group, no row, and the tool emits nothing. A group without its row cannot commit. A
//!    `parent_id` that does not exist is the core's `NotFound`: the transaction rolls back, and no
//!    row is written (an argument error is not a disposition: M3 amendment, item 3).

use std::collections::BTreeSet;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::audit::{append_audit_conn, AuditEntry};
use super::grant::begin_immediate;
use super::steps::McpReason;
use super::tools::{clip, within_cap, ToolError, RESULT_CAP_BYTES};
use crate::commands::groups::create_group_conn;
use crate::error::AppError;
use crate::models::group::Group;

/// The `tool` of every `create_group` row.
pub const CREATE_GROUP: &str = "create_group";

/// The longest group name, in characters (Unicode scalar values) of the name as given.
pub const GROUP_NAME_MAX_CHARS: usize = 200;

/// The longest `parent_id`, in bytes (a v4 UUID is 36; the same bound as `create_job`'s ids).
pub const PARENT_ID_MAX_BYTES: usize = 64;

/// The name in the audit row's `args`, in serialised bytes: room for 200 characters of any width,
/// escapes included.
pub(crate) const AUDIT_NAME_MAX_BYTES: usize = 6 * GROUP_NAME_MAX_CHARS;

/// The refusal of an empty `parent_id` (B7 amendment, item 3).
pub const PARENT_ID_EMPTY: &str =
    "`parent_id` is empty: a group goes under an existing group; projects (top-level groups) are Anton's";

/// The tool's arguments. `parent_id` is required: a new group always goes under an existing one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateGroupArgs {
    pub name: String,
    pub parent_id: String,
}

/// What `create_group` answers: the group as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CreateGroupResult {
    pub group_id: String,
    /// The name as stored (trimmed).
    pub name: String,
    pub parent_id: Option<String>,
    pub created_at_utc: String,
}

/// The call's argument text for the audit row: a JSON object, each field cut to its bound.
pub fn audit_args(args: &CreateGroupArgs) -> String {
    serde_json::json!({
        "name": clip(&args.name, AUDIT_NAME_MAX_BYTES).0,
        "parent_id": clip(&args.parent_id, PARENT_ID_MAX_BYTES).0,
    })
    .to_string()
}

/// A group name's bounds (`create_group`, `rename_group`): at most [`GROUP_NAME_MAX_CHARS`]
/// characters as given, not empty after trimming. On success, the name to store (trimmed).
pub(crate) fn checked_name(name: &str) -> Result<String, ToolError> {
    let chars = name.chars().count();
    if chars > GROUP_NAME_MAX_CHARS {
        return Err(ToolError::refused(format!("`name` is {chars} characters; at most {GROUP_NAME_MAX_CHARS}")));
    }
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ToolError::refused("`name` is empty"));
    }
    Ok(trimmed.to_string())
}

/// The bounds of step 1; on success, the name to store (trimmed). Sizes only, never the text.
pub fn check_args(args: &CreateGroupArgs) -> Result<String, ToolError> {
    let name = checked_name(&args.name)?;
    let p = &args.parent_id;
    if p.is_empty() {
        return Err(ToolError::refused(PARENT_ID_EMPTY));
    }
    if p.len() > PARENT_ID_MAX_BYTES {
        return Err(ToolError::refused(format!("`parent_id` is {} bytes; at most {PARENT_ID_MAX_BYTES}", p.len())));
    }
    Ok(name)
}

/// The ids of the projects (the top-level groups, `parent_id IS NULL`).
pub(crate) fn root_ids_conn(conn: &Connection) -> Result<BTreeSet<String>, AppError> {
    let mut stmt = conn.prepare("SELECT id FROM groups WHERE parent_id IS NULL")?;
    let ids = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<BTreeSet<String>>>()?;
    Ok(ids)
}

/// The root-set post-condition (B7 amendment, item 2), run just before a commit: the projects are
/// the ones read at the start of the transaction. A tripwire over the cores, not the guard itself.
pub(crate) fn check_roots_unchanged(conn: &Connection, before: &BTreeSet<String>) -> Result<(), AppError> {
    let after = root_ids_conn(conn)?;
    if &after == before {
        return Ok(());
    }
    let gained = after.difference(before).count();
    let lost = before.difference(&after).count();
    Err(AppError::Internal(format!(
        "the set of projects changed inside the transaction ({gained} gained, {lost} lost); rolled back"
    )))
}

/// Step 2: the insert and its audit row in **one** `BEGIN IMMEDIATE` transaction, under the root-set
/// post-condition. `name` is already checked and trimmed ([`check_args`]).
pub fn create_group_audited_conn(conn: &Connection, name: &str, parent_id: &str, audit_args: &str) -> Result<Group, AppError> {
    let tx = begin_immediate(conn)?;
    let roots = root_ids_conn(&tx)?;
    let group = create_group_conn(&tx, name, Some(parent_id))?;
    let reasons = [McpReason { row: "group".into(), message: format!("created {}", group.id) }];
    append_audit_conn(
        &tx,
        &AuditEntry { tool: CREATE_GROUP, args: audit_args, disposition: None, reasons: &reasons, job_id: None, grant_id: None },
    )?;
    check_roots_unchanged(&tx, &roots)?;
    tx.commit()?;
    Ok(group)
}

/// `create_group` (the module docs' order), over a connection the caller has locked.
pub fn run_create_group(conn: &Connection, args: &CreateGroupArgs) -> Result<CreateGroupResult, ToolError> {
    let name = check_args(args)?;
    let group = create_group_audited_conn(conn, &name, &args.parent_id, &audit_args(args))
        .map_err(ToolError::from_app)?;
    within_cap(
        CreateGroupResult { group_id: group.id, name: group.name, parent_id: group.parent_id, created_at_utc: group.created_at },
        RESULT_CAP_BYTES,
    )
}
