//! The organization writes registered in the `rmcp` service (ADR-027, B7 amendment, items 4–6, 9,
//! 11 and 13; unit U4 A2): `move_jobs`, `rename_group` and `move_group`. Each is a thin shell over its
//! core in `crate::mcp::organize`, like `create_group`: typed arguments with `deny_unknown_fields`,
//! the core under `DbState` locked once on the blocking pool (`McpService::with_db`), and
//! [`respond`].
//!
//! **`groups:changed`** (item 9, F6: the event now means "the organization changed"). Once the core
//! has returned a change (`moved` / `renamed`) — so its transaction is committed and `DbState`
//! released — the tool emits the payload-free event once through [`announce_groups_changed`]. A
//! policy refusal, an `unchanged` outcome and any error emit nothing.
//!
//! **`move_jobs.group_id` is required and nullable** (item 4). The field is `Option<Option<String>>`
//! with `#[serde(default, deserialize_with = "present")]`: an omitted key is `None` (refused by the
//! core: never "ungroup"), an explicit `null` is `Some(None)` (no group). The published schema puts
//! `group_id` into `required` with `type: ["string", "null"]` by a struct-level schemars transform
//! ([`group_id_required_nullable`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::{JsonSchema, Schema};
use rmcp::{tool, tool_router, ErrorData};
use serde::{Deserialize, Deserializer};
use serde_json::json;

use super::m3b_tools::announce_groups_changed;
use super::read_tools::respond;
use super::service::{recovery_sentence, McpService};
use crate::mcp::organize::{
    run_move_group, run_move_jobs, run_rename_group, MoveGroupArgs, MoveGroupResult, MoveJobsArgs, MoveJobsResult, RenameGroupArgs,
    RenameGroupResult,
};

/// `move_jobs`' description (item 11).
pub const MOVE_JOBS_DESCRIPTION: &str = concat!(
    "File jobs under one group (metadata only: no file, coordinate or charge changes; spends nothing). ",
    "job_ids: 1 to 100 ids from list_jobs. group_id: a group id from list_groups, or null to take the ",
    "jobs out of every group; it must be given. Any job can be moved, Anton's included. All or nothing: ",
    "one unknown id, or a job already in another project than the destination's, moves no job (a job ",
    "in no group may go into any project); a move across projects is refused with outcome refused and ",
    "its reasons. A group directly at the top is a project; a job may sit in it. The result gives the ",
    "destination's path and how many sub-groups it has (jobs sit beside them, not in them), and each ",
    "moved job's previous group. Written to the audit log. ",
    recovery_sentence!()
);

/// `rename_group`'s description (item 11).
pub const RENAME_GROUP_DESCRIPTION: &str = concat!(
    "Rename a group (metadata only). group_id from list_groups; name: at most 200 characters, stored ",
    "trimmed; names need not be unique. A project (a top-level group) is Anton's and cannot be ",
    "renamed. Written to the audit log with the previous name. ",
    recovery_sentence!()
);

/// `move_group`'s description (item 11).
pub const MOVE_GROUP_DESCRIPTION: &str = concat!(
    "Move a group, with everything under it, under another group (metadata only). new_parent_id must ",
    "be a group: a group cannot be made a project, a project cannot be moved, and a group cannot leave ",
    "its project; a group cannot go under itself or its own sub-group. Written to the audit log. ",
    recovery_sentence!()
);

/// Any present value, `null` included, wrapped in `Some`: with `#[serde(default)]` an omitted key
/// stays `None`, so "omitted" and "null" are told apart.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// The schema of `move_jobs`' arguments: `group_id` required, a string (1–64 bytes) or `null`.
fn group_id_required_nullable(schema: &mut Schema) {
    let Some(object) = schema.as_object_mut() else { return };
    if let Some(group_id) = object.get_mut("properties").and_then(|p| p.get_mut("group_id")) {
        let description = group_id.get("description").cloned();
        *group_id = json!({ "type": ["string", "null"], "minLength": 1, "maxLength": 64 });
        if let Some(d) = description {
            group_id["description"] = d;
        }
    }
    let required = object.entry("required").or_insert_with(|| json!([]));
    if let Some(list) = required.as_array_mut() {
        if !list.contains(&json!("group_id")) {
            list.push(json!("group_id"));
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars", transform = group_id_required_nullable)]
pub struct MoveJobsToolArgs {
    /// 1 to 100 distinct job ids (from list_jobs), each at most 64 characters.
    #[schemars(length(min = 1, max = 100), extend("uniqueItems" = true, "items" = { "type": "string", "minLength": 1, "maxLength": 64 }))]
    pub job_ids: Vec<String>,
    /// The destination group's id (from list_groups), or null for no group. Required.
    #[serde(default, deserialize_with = "present")]
    pub group_id: Option<Option<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct RenameGroupToolArgs {
    /// The group's id (from list_groups); not a project.
    #[schemars(length(min = 1, max = 64))]
    pub group_id: String,
    /// The new name: at most 200 characters, not blank; stored trimmed.
    #[schemars(length(min = 1, max = 200))]
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub struct MoveGroupToolArgs {
    /// The group to move (from list_groups); not a project.
    #[schemars(length(min = 1, max = 64))]
    pub group_id: String,
    /// The group it goes under, in the same project. Required: a group cannot be made a project.
    #[schemars(length(min = 1, max = 64))]
    pub new_parent_id: String,
}

#[tool_router(router = organize_tools_router, vis = "pub(super)")]
impl McpService {
    #[tool(description = MOVE_JOBS_DESCRIPTION)]
    async fn move_jobs(&self, Parameters(a): Parameters<MoveJobsToolArgs>) -> Result<CallToolResult, ErrorData> {
        let args = MoveJobsArgs { job_ids: a.job_ids, group_id: a.group_id };
        let emit = self.write_wiring.env.emit.clone();
        let done = self.with_db(move |c| run_move_jobs(c, &args)).await;
        // `with_db` has returned: the transaction is committed and `DbState` released.
        if matches!(done, Ok(MoveJobsResult::Moved { .. })) {
            announce_groups_changed(&*emit);
        }
        Ok(respond("move_jobs", done))
    }

    #[tool(description = RENAME_GROUP_DESCRIPTION)]
    async fn rename_group(&self, Parameters(a): Parameters<RenameGroupToolArgs>) -> Result<CallToolResult, ErrorData> {
        let args = RenameGroupArgs { group_id: a.group_id, name: a.name };
        let emit = self.write_wiring.env.emit.clone();
        let done = self.with_db(move |c| run_rename_group(c, &args)).await;
        if matches!(done, Ok(RenameGroupResult::Renamed { .. })) {
            announce_groups_changed(&*emit);
        }
        Ok(respond("rename_group", done))
    }

    #[tool(description = MOVE_GROUP_DESCRIPTION)]
    async fn move_group(&self, Parameters(a): Parameters<MoveGroupToolArgs>) -> Result<CallToolResult, ErrorData> {
        let args = MoveGroupArgs { group_id: a.group_id, new_parent_id: a.new_parent_id };
        let emit = self.write_wiring.env.emit.clone();
        let done = self.with_db(move |c| run_move_group(c, &args)).await;
        if matches!(done, Ok(MoveGroupResult::Moved { .. })) {
            announce_groups_changed(&*emit);
        }
        Ok(respond("move_group", done))
    }
}
