//! `%maxcore` and the memory verdict for an MCP job (ADR-027 decision 4; C8), computed **before step
//! A**, outside any lock: [`crate::commands::memory::memory_estimate_with`] and
//! `local_fitted_maxcore_with` lock `DbState` themselves, so nothing here takes a lock of its own
//! (a second lock on the same mutex would deadlock).
//!
//! **`%maxcore`** ([`mcp_maxcore`]) is the app's one rule, the shared core
//! [`crate::commands::memory::fitted_maxcore_for`] (ADR-024 o27.3, o27.12.4), which the fan-outs'
//! `fitted_maxcore` command calls too:
//! - Local: the builder's local default, `local_fitted_maxcore_with` (P; 300 when P is below it;
//!   2000 when this machine's RAM is unknown);
//! - a server: the 5.5 proposal P for its stored RAM at its core mask's distinct CPUs; **300 when P
//!   is below it** (`ServerProposal`, `clamped`); [`crate::memory::SERVER_DEFAULT_MAXCORE_MIB`] only
//!   when its RAM is unknown or it has no usable mask (`ServerDefault`). The verdict then says
//!   `Unknown` or `Warns`, so such a job is P4. Ungated: an unverified profile still gets a value.
//!
//! **The verdict** ([`memory_verdict_for`], on the assembled input with the app's `%maxcore`):
//! `Warns` when the RAM or the disk warns; `Unknown` when any fact or the estimate itself is missing
//! (fail closed: what cannot be shown to fit is not `Fits`); else `Fits`.

use std::path::Path;


use super::classify::{MemoryVerdict, Target};
use crate::commands::memory::{fitted_maxcore_for, memory_estimate_with};
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::memory::{DiskCheck, EstimateState, MemoryCheck, RamCheck};

/// Where the app's `%maxcore` came from, for the response ("set by the app"): the shared core's.
pub use crate::commands::memory::MaxcoreSource;

/// The app's `%maxcore` for one job, in MiB: the shared core's answer.
pub type McpMaxcore = crate::commands::memory::FittedMaxcore;

/// The one check that judges `target` in a memory-estimate reply.
fn check_for(
    db: &DbState,
    meminfo: &Path,
    data_dir: &Path,
    input: &str,
    target: &Target,
) -> Result<MemoryCheck, AppError> {
    match target {
        Target::Local => Ok(memory_estimate_with(db, meminfo, data_dir, 0, input, None)?.local),
        Target::Server { profile_id } => memory_estimate_with(db, meminfo, data_dir, 0, input, Some(profile_id))?
            .server
            .map(|s| s.check)
            .ok_or_else(|| AppError::Internal(format!("no memory check came back for server {profile_id}"))),
    }
}

/// The app's `%maxcore` on `target` (decision 4): the shared core, so MCP and the fan-outs can never
/// disagree for one server. Takes no lock of its own (the core locks `DbState` itself).
pub fn mcp_maxcore(db: &DbState, meminfo: &Path, data_dir: &Path, target: &Target) -> Result<McpMaxcore, AppError> {
    let profile = match target {
        Target::Local => None,
        Target::Server { profile_id } => Some(profile_id.as_str()),
    };
    fitted_maxcore_for(db, meminfo, data_dir, profile)
}

/// The three-state verdict of one check (C8). Pure.
pub fn verdict_of(check: &MemoryCheck) -> MemoryVerdict {
    if check.warns {
        return MemoryVerdict::Warns;
    }
    let ram_known = matches!(check.ram, RamCheck::Known { warns: Some(_), .. });
    let disk_known = matches!(check.disk, DiskCheck::Known { .. });
    let estimated = matches!(check.estimate, EstimateState::Estimated(_));
    if ram_known && disk_known && estimated {
        MemoryVerdict::Fits
    } else {
        MemoryVerdict::Unknown
    }
}

/// The memory verdict for the assembled `input` on `target` (decision 4; C8). Takes no lock of its
/// own: `memory_estimate_with` locks `DbState` itself.
pub fn memory_verdict_for(
    db: &DbState,
    meminfo: &Path,
    data_dir: &Path,
    input: &str,
    target: &Target,
) -> Result<MemoryVerdict, AppError> {
    Ok(verdict_of(&check_for(db, meminfo, data_dir, input, target)?))
}
