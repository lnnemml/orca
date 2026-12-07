//! `list_groups` (ADR-027 decision 7; W1-M amendment, item 7): the job groups (ADR-019), paged. The
//! tree is built from `parent_id`; `None` is a root-level group. Two filters, both applied before
//! paging (so `total_count` counts the matches): `name_contains`, an ASCII case-insensitive substring
//! (as `list_molecules`' `LIKE`), and `name_equals`, a byte-exact name — the duplicate check in one
//! call. The page stays at [`GROUPS_MAX`].

use rusqlite::Connection;
use serde::Serialize;

use super::{clip, within_cap, ToolError, RESULT_CAP_BYTES};
use crate::commands::groups::list_groups_conn;

pub const GROUPS_DEFAULT: usize = 50;
pub const GROUPS_MAX: usize = 100;
pub const GROUP_NAME_MAX_BYTES: usize = 120;
/// A name filter longer than this is refused.
pub const GROUP_NAME_FILTER_MAX_CHARS: usize = 200;

/// One group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupView {
    pub id: String,
    pub name: String,
    pub name_truncated: bool,
    pub parent_id: Option<String>,
    pub created_at_utc: String,
}

/// One page of groups, in creation order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupsPage {
    pub groups: Vec<GroupView>,
    pub total_count: usize,
    pub offset: usize,
    pub limit: usize,
    /// The next page's offset; `None` on the last page.
    pub next_offset: Option<usize>,
}

/// `list_groups`: one page, in `list_groups_conn`'s order (`created_at, id`).
pub fn list_groups(
    conn: &Connection,
    name_contains: Option<&str>,
    name_equals: Option<&str>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<GroupsPage, ToolError> {
    for (arg, value) in [("name_contains", name_contains), ("name_equals", name_equals)] {
        if value.is_some_and(|v| v.chars().count() > GROUP_NAME_FILTER_MAX_CHARS) {
            return Err(ToolError::refused(format!("{arg} is longer than {GROUP_NAME_FILTER_MAX_CHARS} characters")));
        }
    }
    let needle = name_contains.map(str::to_ascii_lowercase);
    let all: Vec<_> = list_groups_conn(conn)
        .map_err(ToolError::App)?
        .into_iter()
        .filter(|g| needle.as_ref().is_none_or(|n| g.name.to_ascii_lowercase().contains(n.as_str())))
        .filter(|g| name_equals.is_none_or(|e| g.name == e))
        .collect();
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(GROUPS_DEFAULT).clamp(1, GROUPS_MAX);
    let total_count = all.len();
    let groups: Vec<GroupView> = all
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|g| {
            let (name, name_truncated) = clip(&g.name, GROUP_NAME_MAX_BYTES);
            GroupView { id: g.id, name, name_truncated, parent_id: g.parent_id, created_at_utc: g.created_at }
        })
        .collect();
    let end = offset.saturating_add(groups.len());
    let page = GroupsPage { groups, total_count, offset, limit, next_offset: (end < total_count).then_some(end) };
    within_cap(page, RESULT_CAP_BYTES)
}
