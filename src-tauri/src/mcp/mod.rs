//! The MCP orchestration server's core (ADR-027): the guard that decides whether an AI model may
//! spend compute (unit M1a, pure), the DB-level grant core, steps and resolver around it (unit M1b
//! Part A), and the sidecar's SMILES call (M1b Part B). The grant's Tauri commands are
//! `commands::mcp`; the `submit_job` guard is wired into the commands that submit by hand. The
//! transport cores (M2a Part A, [`server`]) are built and tested but not yet wired into the app.
//!
//! - [`header`] parses the model's header under the closed grammar of ADR-027 decision 3: `!`
//!   lines, `%…end` blocks (depth-tracked, `#` comments and quoted strings masked), `#` comments
//!   and blank lines. Anything else is a grammar violation.
//! - [`signature`] builds the method signature (decision 6) and holds the Rust copy of the TS
//!   `NON_METHOD` list, pinned to it by a parity test.
//! - [`allowlist`] judges every block, key, sub-block and value against decision 6's table.
//! - [`charge_mult`] reads a source job's charge and multiplicity strictly from its `* xyz` line.
//! - [`classify`] is `classify_mcp_job`: REFUSED rows R1–R9 first, then PROPOSED rows P1–P5, else
//!   SUBMITTED. It **fails closed**: what it does not recognise is never SUBMITTED.
//! - [`assemble`] builds the input (header, the app's `%maxcore`, the coordinate block) and
//!   re-parses it as its post-condition (rule #9).
//! - [`grant`] creates, revokes and reads the grant (schema v24), and builds the classifier's
//!   `GrantSnapshot`; every write is a `BEGIN IMMEDIATE` transaction.
//! - [`steps`] is step A (charge and insert), step C (finish or refund), the crash reconciliation
//!   and the `submit_job` guard.
//! - [`resolve`] maps a geometry reference (`job:`, `molecule:`, `smiles:`) to a `ResolvedSource`.
//! - [`sidecar_smiles`] is the resolver's SMILES seam over HTTP, with its post-condition.
//! - [`preflight`] computes the app's `%maxcore` and the memory verdict before step A.
//! - [`switch`] is the `mcp_enabled` row, which the generic `set_setting` refuses.
//! - [`server`] is the transport (M2a): the lock, the socket, the `rmcp` server with `get_grant`,
//!   the admission gate, the lifecycle and the `orcastudio --mcp` relay.
//! - [`tools`] holds the read tools' cores (M2b Part A): `list_jobs`, `get_job`, `get_results`,
//!   `get_geometry`, `measure`, `read_output`, `search_manual`, `list_run_targets`,
//!   `memory_estimate` and `list_groups`, each with its character cap, and `wait_for_jobs` (M3b:
//!   the bounded long-poll, registered by `server::m3b_tools`).
//! - [`cancel`] and [`create_group`] are the M3b write cores (registered by `server::m3b_tools`):
//!   `cancel_job` (only `origin = 'mcp'`, never a `Draft`; a pre-row, `cancel_job_core`, an
//!   outcome row) and `create_group` (under a required parent: the insert and its audit row in one
//!   transaction, with the root-set post-condition).
//! - [`organize`] holds the organization writes (B7 amendment, items 4–8): `move_jobs`,
//!   `rename_group` and `move_group`, each one transaction with its audit rows, the project rule (F2)
//!   and the root-set post-condition; registered by `server::organize_tools`.
//! - [`group_tree`] is the group tree as the tools read it (B7 amendment, item 10): the bounded
//!   chain walk to a group's project, its path text, and the port of the picker's path search.
//! - [`retarget`] is Anton's retarget of a Claude draft (M4d amendment): another run target, its
//!   `%maxcore` re-fitted in the same transaction that stores the target, its reasons and an
//!   `app:retarget` audit row (the command is `commands::mcp::retarget_mcp_draft`).
//! - [`claude_jobs`] and [`audit_view`] are Settings → MCP's cores (M4a): "Cancel Claude's jobs"
//!   (one selection, queued first, each job through Anton's per-job cancel body) with its summary,
//!   and the audit log's pages (keyset on `id`, `args` cut and marked, unreadable `reasons` shown
//!   raw, never failing the page).
//!
//! The module page is `wiki/modules/mcp-server.md`.

pub mod allowlist;
pub mod assemble;
pub mod audit;
pub mod audit_view;
pub mod cancel;
pub mod charge_mult;
pub mod claude_jobs;
pub mod classify;
pub mod create_group;
#[cfg(unix)]
pub mod create_job;
pub mod grant;
pub mod group_tree;
pub mod header;
pub mod organize;
pub mod preflight;
pub mod resolve;
pub mod retarget;
#[cfg(unix)]
pub mod server;
pub mod sidecar_smiles;
pub mod signature;
#[cfg(unix)]
pub mod step_b;
pub mod steps;
pub mod switch;
pub mod tools;

#[cfg(test)]
mod allowlist_tests;
#[cfg(test)]
mod assemble_tests;
#[cfg(test)]
mod audit_view_tests;
#[cfg(test)]
mod cancel_tests;
#[cfg(test)]
mod charge_mult_tests;
#[cfg(test)]
mod classify_tests;
#[cfg(test)]
mod claude_jobs_tests;
#[cfg(test)]
mod create_group_tests;
#[cfg(all(test, unix))]
pub(crate) mod create_job_test_support;
#[cfg(all(test, unix))]
mod create_job_tests;
#[cfg(test)]
mod grant_tests;
#[cfg(test)]
mod group_tree_tests;
#[cfg(test)]
mod header_tests;
#[cfg(test)]
mod irc_source_tests;
#[cfg(test)]
mod organize_tests;
#[cfg(test)]
mod preflight_tests;
#[cfg(test)]
mod resolve_tests;
#[cfg(test)]
mod retarget_tests;
#[cfg(test)]
mod sidecar_smiles_tests;
#[cfg(test)]
mod signature_tests;
#[cfg(test)]
mod step_a_tests;
#[cfg(all(test, unix))]
mod step_b_tests;
#[cfg(test)]
mod steps_tests;
#[cfg(test)]
mod submit_guard_tests;
#[cfg(test)]
pub(crate) mod test_db;
