//! The SI export — the PURE CORE (ADR-021 B12 amendment, items 1, 3, 5, 6, 8, 9 and 10). The fourth
//! projection of a job group: a nested folder tree with readable names, `INDEX.csv`, the optimised
//! geometries in `SI_geometries/`, `JOB_INFO.txt` per job, `README.txt` and a `ManifestV2`. The codes
//! themselves are `commands::si_codes` (the rules) and `commands::si_codes_store` (the table); the
//! database reads, the copy and the two Tauri commands are `commands::si_export_run`.
//!
//! **Main risk, chemistry:** an xyz in `SI_geometries/` is what a reader of the paper takes as an
//! optimised structure. It is exactly the stored `final_geometry` (Å at the parser boundary, rule
//! #11), qualified only by the stored verdict ([`classify::qualifies`]), and the post-condition
//! ([`verify`]) reads every written file back and compares it with the snapshot it was written
//! from.
//!
//! The submodules, each pure except `verify` (which reads the written files):
//! - [`layout`] — folder order, the top-level units, the directory names;
//! - [`classify`] — the keyword predicates (`OptTS`, IRC, MD, `Constraints`), `method`, and the
//!   qualification for `SI_geometries/`;
//! - [`plan`] — the snapshot, and the per-job facts every file is written from;
//! - [`text`] — `INDEX.csv`, `JOB_INFO.txt`, the xyz files and `README.txt`;
//! - [`manifest`] — `ManifestV2`;
//! - [`verify`] — the post-conditions (item 10).

pub mod classify;
pub mod layout;
pub mod manifest;
pub mod plan;
pub mod text;
pub mod verify;

#[cfg(test)]
mod tests;
