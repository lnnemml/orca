//! Tauri command handlers, grouped by domain.

pub mod export;
pub mod export_group;
pub mod groups;
pub mod jobs;
pub mod manual;
pub mod mcp;
pub mod memory;
pub mod molecules;
pub mod reactions;
pub mod remote_jobs;
pub mod reparse;
pub mod server_profiles;
pub mod settings;
// Stable SI codes (ADR-021 B12 amendment, item 2): the pure core, and the table's reads and writes.
pub mod si_codes;
pub mod si_codes_store;
// The SI export (ADR-021 B12 amendment): the pure core, and its database reads, copy and commands.
pub mod si_export;
pub mod si_export_run;
pub mod transliterate;
