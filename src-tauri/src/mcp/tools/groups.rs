//! `list_groups` (ADR-027 decision 7; W1-M amendment, item 7; B7 amendment, item 10): the job groups
//! (ADR-019), paged, each with its project and path. The tree is built from `parent_id`; `None` is a
//! project (a top-level group, ADR-030 §1).
//!
//! **Per group**, besides its own fields: `project_id` (the root of its chain; a project's own id),
//! `path` (the names root → group joined by `" › "`, cut to
//! [`GROUP_PATH_MAX_BYTES`](crate::mcp::group_tree::GROUP_PATH_MAX_BYTES) serialised bytes) and
//! `path_truncated`. The chains are walked over the one `list_groups_conn` read
//! ([`GroupIndex`]), bounded by the group count; a dangling parent or a cycle refuses the whole call
//! ("group hierarchy is corrupt") rather than serve a wrong path.
//!
//! **Filters**, all applied (AND) before paging, so `total_count` counts the matches:
//! `name_contains`, an ASCII case-insensitive substring (as `list_molecules`' `LIKE`);
//! `name_equals`, a byte-exact name — the duplicate check in one call; `project`, a project's id (an
//! id that is not a project is refused naming its project; an unknown one is refused); and
//! `path_contains`, the picker's ordered-token rule ([`matches_tokens`], F3).
//!
//! **The page** is at most [`GROUPS_MAX`] = 50 (B7 amendment, item 10: a row with its 360-byte path
//! is ≈ 735 bytes, so 100 would be over [`RESULT_CAP_BYTES`]); a larger `limit` is clamped, and the
//! result's `limit` says so. No filesystem.

use rusqlite::Connection;
use serde::Serialize;

use super::{clip, echo, within_cap, ToolError, RESULT_CAP_BYTES};
use crate::commands::groups::list_groups_conn;
use crate::error::AppError;
use crate::mcp::group_tree::{matches_tokens, query_tokens, search_form, GroupIndex, TreeError};

pub const GROUPS_DEFAULT: usize = 50;
pub const GROUPS_MAX: usize = 50;
pub const GROUP_NAME_MAX_BYTES: usize = 120;
/// A name filter longer than this is refused.
pub const GROUP_NAME_FILTER_MAX_CHARS: usize = 200;
/// A `path_contains` longer than this is refused.
pub const PATH_FILTER_MAX_CHARS: usize = 200;
/// The longest `project`, in bytes (a v4 UUID is 36; the bound of every id argument).
pub const PROJECT_ID_MAX_BYTES: usize = 64;

/// One group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupView {
    pub id: String,
    pub name: String,
    pub name_truncated: bool,
    pub parent_id: Option<String>,
    pub created_at_utc: String,
    /// The root of its chain: its project (its own id for a project).
    pub project_id: String,
    /// The names root → group, joined by `" › "`, cut to 360 serialised bytes.
    pub path: String,
    pub path_truncated: bool,
}

/// One page of groups, in creation order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupsPage {
    pub groups: Vec<GroupView>,
    pub total_count: usize,
    pub offset: usize,
    /// The page size served: the asked `limit` clamped to 1..=[`GROUPS_MAX`].
    pub limit: usize,
    /// The next page's offset; `None` on the last page.
    pub next_offset: Option<usize>,
}

/// What `list_groups` is asked: the filters and the page.
#[derive(Debug, Clone, Copy, Default)]
pub struct GroupsQuery<'a> {
    pub name_contains: Option<&'a str>,
    pub name_equals: Option<&'a str>,
    pub project: Option<&'a str>,
    pub path_contains: Option<&'a str>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

/// A corrupt tree is the app's fault, not the caller's: an internal error that names the group.
pub(crate) fn corrupt(e: TreeError) -> ToolError {
    ToolError::App(AppError::Internal(e.to_string()))
}

/// The argument bounds, refused before anything is read. Sizes only, never the text.
fn check_query(q: &GroupsQuery<'_>) -> Result<(), ToolError> {
    for (arg, value, max) in [
        ("name_contains", q.name_contains, GROUP_NAME_FILTER_MAX_CHARS),
        ("name_equals", q.name_equals, GROUP_NAME_FILTER_MAX_CHARS),
        ("path_contains", q.path_contains, PATH_FILTER_MAX_CHARS),
    ] {
        if value.is_some_and(|v| v.chars().count() > max) {
            return Err(ToolError::refused(format!("{arg} is longer than {max} characters")));
        }
    }
    if let Some(p) = q.project {
        if p.is_empty() {
            return Err(ToolError::refused("`project` is empty"));
        }
        if p.len() > PROJECT_ID_MAX_BYTES {
            return Err(ToolError::refused(format!("`project` is {} bytes; at most {PROJECT_ID_MAX_BYTES}", p.len())));
        }
    }
    Ok(())
}

/// `list_groups`: one page, in `list_groups_conn`'s order (`created_at, id`).
pub fn list_groups(conn: &Connection, q: &GroupsQuery<'_>) -> Result<GroupsPage, ToolError> {
    check_query(q)?;
    let all = list_groups_conn(conn).map_err(ToolError::App)?;
    let index = GroupIndex::new(&all);
    let chains = (0..all.len()).map(|i| index.chain_at(i)).collect::<Result<Vec<_>, _>>().map_err(corrupt)?;

    if let Some(project) = q.project {
        let Some(at) = index.position(project) else {
            return Err(ToolError::refused(format!("`project` {} does not exist", echo(project))));
        };
        if chains[at].len() > 1 {
            return Err(ToolError::refused(format!(
                "`project` {} is not a project (a top-level group); its project is {}",
                echo(project),
                index.project_id(&chains[at])
            )));
        }
    }
    let needle = q.name_contains.map(str::to_ascii_lowercase);
    let tokens = q.path_contains.map(query_tokens).filter(|t| !t.is_empty());
    // Each name's search form once, so a path's segments are not normalised again for every group
    // under them.
    let forms: Vec<String> = if tokens.is_some() { all.iter().map(|g| search_form(&g.name)).collect() } else { Vec::new() };

    let matches: Vec<usize> = (0..all.len())
        .filter(|&i| needle.as_ref().is_none_or(|n| all[i].name.to_ascii_lowercase().contains(n.as_str())))
        .filter(|&i| q.name_equals.is_none_or(|e| all[i].name == e))
        .filter(|&i| q.project.is_none_or(|p| index.project_id(&chains[i]) == p))
        .filter(|&i| {
            tokens.as_ref().is_none_or(|t| {
                let segments: Vec<&str> = chains[i].iter().map(|&s| forms[s].as_str()).collect();
                matches_tokens(&segments, t)
            })
        })
        .collect();

    let offset = q.offset.unwrap_or(0);
    let limit = q.limit.unwrap_or(GROUPS_DEFAULT).clamp(1, GROUPS_MAX);
    let total_count = matches.len();
    let groups: Vec<GroupView> = matches
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|i| {
            let g = &all[i];
            let (name, name_truncated) = clip(&g.name, GROUP_NAME_MAX_BYTES);
            let (path, path_truncated) = index.path_text(&chains[i]);
            GroupView {
                id: g.id.clone(),
                name,
                name_truncated,
                parent_id: g.parent_id.clone(),
                created_at_utc: g.created_at.clone(),
                project_id: index.project_id(&chains[i]).to_string(),
                path,
                path_truncated,
            }
        })
        .collect();
    let end = offset.saturating_add(groups.len());
    let page = GroupsPage { groups, total_count, offset, limit, next_offset: (end < total_count).then_some(end) };
    within_cap(page, RESULT_CAP_BYTES)
}

/// One group's place in the tree, as a write tool's result reports it (`create_job`'s, B7
/// amendment, item 10): its path and how many direct sub-groups it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPlace {
    pub path: String,
    pub path_truncated: bool,
    pub subgroup_count: usize,
}

/// The place of group `id`, over one `list_groups_conn` read and the same walk as [`list_groups`].
/// A corrupt chain is an error naming it.
pub(crate) fn group_place_conn(conn: &Connection, id: &str) -> Result<GroupPlace, AppError> {
    let all = list_groups_conn(conn)?;
    let index = GroupIndex::new(&all);
    let chain = index.chain(id).map_err(|e| AppError::Internal(e.to_string()))?;
    let (path, path_truncated) = index.path_text(&chain);
    Ok(GroupPlace { path, path_truncated, subgroup_count: index.child_count(id) })
}
