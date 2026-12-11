//! The job card's two read commands (ADR-031 §8, unit L4): [`get_source_chain`] walks a job's
//! `source_job_id` back to where its geometry came from, and [`list_derived_jobs`] lists the jobs
//! seeded from it. **Read-only**: no write, no filesystem, no lock beyond the one connection.
//!
//! **The walk terminates and never lies.** It follows `source_job_id` at most [`MAX_HOPS`] times and
//! keeps a visited set (the CHECKs and the FK do not forbid a cycle in the data — a `source_job_id`
//! equal to the row's own id satisfies both — so "acyclic by construction" is the writers' promise,
//! not the database's). The walk's end is reported in [`ChainEnd`], in terms of what is *stored*:
//!
//! - [`ChainEnd::Ref`] — the oldest element still has a `source_ref` and no source job: a deleted
//!   source (§6, the ref stays), a `molecule:` or a `smiles:` ref. The ref is returned as text and is
//!   **not** resolved or guessed into a job;
//! - [`ChainEnd::Root`] — the oldest element names no source: a None job, or an Unrecorded one (its
//!   `source_note` is on the element);
//! - [`ChainEnd::Cycle`] — the walk met a job it had already visited (a corrupt row; the walk stops
//!   instead of looping);
//! - [`ChainEnd::Capped`] — [`MAX_HOPS`] hops were followed and the oldest element still has a
//!   source job; the chain shown is the newest part of a longer one.
//!
//! The frame label ("точка 3", "конформер 1") is **not** built here: each element carries its own
//! stored `source_ref` — the frame of the *previous* element it was seeded from — and the TypeScript
//! display parser (`src/jobs/lineage.ts`) builds the label from it.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use tauri::State;

use crate::commands::jobs::get_job_conn;
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::models::job::JobStatus;

/// The most `source_job_id` links the walk follows (so a chain has at most `MAX_HOPS + 1` elements).
pub const MAX_HOPS: usize = 32;

/// One job in a source chain, with what it records of its own source.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChainElement {
    pub id: String,
    pub title: String,
    pub status: JobStatus,
    /// The canonical ref of the frame this job was seeded from (the *previous* element's frame, or
    /// the chain's end); `None` for a None or Unrecorded job.
    pub source_ref: Option<String>,
    /// The reason an Unrecorded job has no source; `None` otherwise.
    pub source_note: Option<String>,
}

/// Why the walk stopped (see the module docs). Serialized as `{"kind": "...", ...}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChainEnd {
    /// The oldest element names no source.
    Root,
    /// The oldest element's stored ref, with no job behind it (deleted source, molecule, SMILES).
    Ref { source_ref: String },
    /// The walk met `job_id` a second time.
    Cycle { job_id: String },
    /// [`MAX_HOPS`] hops were followed and the oldest element has a further source job.
    Capped,
}

/// A job's source chain, **newest last**: `elements.last()` is the job asked about.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceChain {
    pub elements: Vec<ChainElement>,
    pub end: ChainEnd,
}

/// One job seeded from a given job. The frame label is built from `source_ref` in TypeScript.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DerivedJob {
    pub id: String,
    pub title: String,
    pub status: JobStatus,
    pub source_ref: Option<String>,
}

/// A row of the walk: the element and the `source_job_id` the next hop follows.
fn chain_row(conn: &Connection, id: &str) -> Result<Option<(ChainElement, Option<String>)>, AppError> {
    let row = conn
        .query_row(
            "SELECT id, title, status, source_ref, source_job_id, source_note FROM jobs WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()?;
    row.map(|(id, title, status, source_ref, next, source_note)| {
        Ok((ChainElement { id, title, status: JobStatus::from_db(&status)?, source_ref, source_note }, next))
    })
    .transpose()
}

/// How a walk ends at `oldest` when no job is left to follow: its stored ref as text, or the root.
fn end_at(oldest: &ChainElement) -> ChainEnd {
    match &oldest.source_ref {
        Some(r) => ChainEnd::Ref { source_ref: r.clone() },
        None => ChainEnd::Root,
    }
}

/// [`get_source_chain`] on a connection. `NotFound` when `job_id` does not exist.
pub(crate) fn get_source_chain_conn(conn: &Connection, job_id: &str) -> Result<SourceChain, AppError> {
    let (mut oldest, mut next) = chain_row(conn, job_id)?.ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;
    let mut visited = vec![oldest.id.clone()];
    // Newest first while walking (`oldest` is the element the walk stands on); reversed at the end.
    let mut elements: Vec<ChainElement> = Vec::new();
    let end = loop {
        let Some(next_id) = next.take() else { break end_at(&oldest) };
        if visited.contains(&next_id) {
            break ChainEnd::Cycle { job_id: next_id };
        }
        // `elements` holds the hops already followed, `oldest` is one more element.
        if elements.len() >= MAX_HOPS {
            break ChainEnd::Capped;
        }
        match chain_row(conn, &next_id)? {
            Some((el, further)) => {
                visited.push(el.id.clone());
                elements.push(std::mem::replace(&mut oldest, el));
                next = further;
            }
            // The id names no row (the FK is off, or a delete path forgot §6): the same state as a
            // deleted source — the ref is all that is known, and it is returned as stored.
            None => break end_at(&oldest),
        }
    };
    elements.push(oldest);
    elements.reverse();
    Ok(SourceChain { elements, end })
}

/// [`list_derived_jobs`] on a connection: the jobs whose `source_job_id` is `job_id`, oldest first.
/// `NotFound` when `job_id` does not exist.
pub(crate) fn list_derived_jobs_conn(conn: &Connection, job_id: &str) -> Result<Vec<DerivedJob>, AppError> {
    get_job_conn(conn, job_id)?;
    let mut stmt = conn.prepare(
        "SELECT id, title, status, source_ref FROM jobs WHERE source_job_id = ?1 ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map(params![job_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, title, status, source_ref) = row?;
        out.push(DerivedJob { id, title, status: JobStatus::from_db(&status)?, source_ref });
    }
    Ok(out)
}

/// The source chain of a job, newest last (ADR-031 §8). Read-only.
#[tauri::command]
pub fn get_source_chain(db: State<'_, DbState>, job_id: String) -> Result<SourceChain, AppError> {
    let conn = db.lock()?;
    get_source_chain_conn(&conn, &job_id)
}

/// The jobs seeded from a job (ADR-031 §8), for "Похідні (N)". Read-only.
#[tauri::command]
pub fn list_derived_jobs(db: State<'_, DbState>, job_id: String) -> Result<Vec<DerivedJob>, AppError> {
    let conn = db.lock()?;
    list_derived_jobs_conn(&conn, &job_id)
}

#[cfg(test)]
mod tests;
