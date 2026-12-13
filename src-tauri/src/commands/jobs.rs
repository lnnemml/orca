//! Job commands: the CRUD + state-machine surface over the `jobs` table.
//!
//! The Tauri commands are thin wrappers that lock the shared connection and
//! delegate to the `*_conn` helpers, which take a `&Connection` directly so the
//! state-machine logic is unit-testable without a running Tauri app.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use tauri::{Manager, State};
use uuid::Uuid;

use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::commands::remote_jobs::SubmitResponse;
use crate::execution_backend::{Backend, ExecutionBackend, JobHandle};
use crate::in_flight::InFlight;
use crate::lineage::{SourceFrame, SourceStamp};
use crate::models::job::{Job, JobStatus};
use crate::run_times::record_run_times_conn;

// --- Connection-level helpers (testable) ------------------------------------

/// Insert a fresh `draft` job and return it fully hydrated. `scene_json` is the
/// optional SceneFragment snapshot (ADR-008 #5), written once here at create
/// time and never updated — the job's input is immutable, so its snapshot is too.
///
/// The authoritative act of unit 1e (ADR-016 amendment): mint the job's
/// `IndexMap<OrcaIndex>` **from the submitted `input_content`, verified against the
/// scene**, and store it in `jobs.index_map_json`. On any text↔scene mismatch or an
/// input form we cannot map, a self-describing skip (`{"skipped": …}`) is stored
/// instead — the job is NOT blocked, and parse falls back to the derived identity map.
/// This is the single mint site, so a clone / "new iteration" (which also calls
/// `create_job`) mints its OWN map from its OWN text — never inherited.
///
/// Writes no geometry source ([`SourceStamp::None`]): a thin wrapper over
/// [`create_job_with_source_conn`], kept for every caller that claims no source.
pub(crate) fn create_job_conn(
    conn: &Connection,
    title: &str,
    input_content: &str,
    scene_json: Option<&str>,
    scene_log_json: Option<&str>,
) -> Result<Job, AppError> {
    create_job_with_source_conn(conn, title, input_content, scene_json, scene_log_json, &SourceStamp::None)
}

/// [`create_job_conn`] with the job's geometry source (ADR-031 §5): the stamp's three columns
/// (`source_ref`, `source_job_id`, `source_note`) are written by the **same INSERT** as the job, so
/// a job never exists with its source still undecided, whatever happens to a caller's later UPDATEs.
/// The columns come from [`SourceStamp::columns`] (a Recorded that is not canonical, or names an id
/// other than its ref's, refuses as an internal error before anything is written), and
/// `source_job_id` is written only if that job exists at the insert (§5: a source deleted between a
/// resolve and the insert leaves the ref with a NULL id, the deleted-source state of §6, instead of
/// failing the FK).
pub(crate) fn create_job_with_source_conn(
    conn: &Connection,
    title: &str,
    input_content: &str,
    scene_json: Option<&str>,
    scene_log_json: Option<&str>,
    stamp: &SourceStamp,
) -> Result<Job, AppError> {
    let source = stamp.columns()?;
    let id = Uuid::new_v4().to_string();
    let index_map_json = serde_json::to_string(&crate::results::mint_stored_index_map(
        input_content,
        scene_json,
    ))
    .map_err(|e| AppError::Internal(format!("serialize index_map_json: {e}")))?;
    // scene_json (the map-minting contract, unit 1e) and scene_log_json (the
    // history, unit 2b) are written by the SAME INSERT — atomic by construction,
    // so a later restore can cross-check the two against each other. The source
    // stamp rides in the same statement (ADR-031 §5).
    conn.execute(
        "INSERT INTO jobs (id, title, input_content, status, scene_json, index_map_json, scene_log_json, \
                           source_ref, source_job_id, source_note) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, (SELECT s.id FROM jobs s WHERE s.id = ?9), ?10)",
        params![
            id,
            title,
            input_content,
            JobStatus::Draft.as_str(),
            scene_json,
            index_map_json,
            scene_log_json,
            source.source_ref,
            source.source_job_id,
            source.source_note
        ],
    )?;
    get_job_conn(conn, &id)
}

/// Create a DFT re-opt CHILD job (Phase 4.5 Stage D unit D2a) and tag it back to
/// the GOAT ensemble job + conformer it came from (`jobs.source_ensemble_job_id` /
/// `source_conformer_index`, migration v15). Reuses [`create_job_conn`] for the
/// insert (so the child mints its OWN `index_map` from its OWN input, like any job)
/// then stamps the two linkage FKs. No scene snapshot: the child is a normal DFT
/// job whose input fully defines it (ADR-008 #5), and its "New iteration" restore
/// uses the input-parse branch — it does not need the ensemble's fragment identity.
///
/// The (charge, multiplicity) post-condition — the anion footgun — is enforced in
/// the TS `buildReoptInput` at the SINGLE construction point (it throws before this
/// command is ever called, so a wrong-charge child input never reaches the create
/// boundary). What this Rust boundary adds is referential integrity: the caller
/// (`create_reopt_job`) refuses when the source ensemble job is gone.
///
/// **Its geometry source (ADR-031 §4)** is claimed as `job:<ensemble>/goat:<index>` and checked by
/// [`stamp_for`](crate::lineage::stamp_for) against the child's own `* xyz` block; the stamp rides in
/// the one INSERT. A member that does not resolve or does not match, or a negative index, gives an
/// Unrecorded stamp with the reason, and the child is still created (D4). The v15 pair is written as
/// before, whatever the stamp.
pub(crate) fn create_reopt_job_conn(
    conn: &Connection,
    title: &str,
    input_content: &str,
    source_ensemble_job_id: &str,
    source_conformer_index: i64,
) -> Result<Job, AppError> {
    let stamp = match crate::lineage::reopt_claim(source_ensemble_job_id, source_conformer_index) {
        Ok(claimed) => crate::lineage::stamp_for(conn, &claimed, input_content)?,
        Err(note) => SourceStamp::unrecorded(note),
    };
    let job = create_job_with_source_conn(conn, title, input_content, None, None, &stamp)?;
    conn.execute(
        "UPDATE jobs SET source_ensemble_job_id = ?1, source_conformer_index = ?2 WHERE id = ?3",
        params![source_ensemble_job_id, source_conformer_index, job.id],
    )?;
    // The re-opt child DEFAULTS into the SOURCE ensemble job's group, if any (ADR-019 group
    // inherit) — the DFT re-opt lands beside the GOAT ensemble it came from. Only the source's
    // id is known here (not the row), so read its CURRENT group_id directly; a missing source
    // (referential integrity is the caller's concern) or an ungrouped one → no stamp, i.e. an
    // ungrouped child (never a fabricated root). Orthogonal to the source FKs stamped above.
    let source_group: Option<String> = conn
        .query_row(
            "SELECT group_id FROM jobs WHERE id = ?1",
            params![source_ensemble_job_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if let Some(group_id) = source_group {
        conn.execute(
            "UPDATE jobs SET group_id = ?1 WHERE id = ?2",
            params![group_id, job.id],
        )?;
    }
    get_job_conn(conn, &job.id)
}

/// Create an OptTS-refinement CHILD job (Phase 4.5 Stage E1a, ADR-020) from a TS-guess
/// geometry. **SOURCE-AGNOSTIC:** `source_job_id` is ANY job — a relaxed scan (today's caller,
/// the scan maximum) or a NEB climbing image (Stage E3). The child is a normal `draft` (the
/// caller `submit_job`s it into the sequential queue), minting its OWN `index_map` from its OWN
/// `! OptTS …` input like any job.
///
/// **Its geometry source (ADR-031 §4):** the caller names the frame it seeded from
/// ([`SourceFrame`]: a scan point, the NEB TS, a mode displacement, …); Rust builds the claimed ref
/// from `source_job_id` + that frame — never a free-text ref — and [`stamp_for`](crate::lineage::stamp_for)
/// resolves it and compares it with the child's own `* xyz` block within 1e-6 Å. The stamp rides in
/// the one INSERT. A frame that does not resolve or does not match gives an Unrecorded stamp with
/// the reason, and the child is still created (D4). Besides the stamp, the TS↔source relationship is
/// the **shared pathway**: if the source is attached to a pathway, the refined TS **joins that same
/// pathway** (reusing [`attach_job_to_pathway_conn`] — one attach mechanism, no second path), so
/// the reaction view groups the guess and its TS together.
///
/// The (charge, multiplicity) and no-Scan/opt-leak post-conditions are enforced in the TS
/// `buildOptTSInput` at the single construction point (it throws before this command is called),
/// so a wrong-charge or Scan-leaking input never reaches this boundary. What this Rust boundary
/// adds is referential integrity: it refuses (`NotFound`) when the source job is gone.
pub(crate) fn create_optts_job_conn(
    conn: &Connection,
    title: &str,
    input_content: &str,
    source_job_id: &str,
    source_frame: &SourceFrame,
) -> Result<Job, AppError> {
    // The source must exist (a clean NotFound instead of a dangling reference).
    let source = get_job_conn(conn, source_job_id)?;
    let stamp = crate::lineage::stamp_for(conn, &source_frame.claim(source_job_id), input_content)?;
    let child = create_job_with_source_conn(conn, title, input_content, None, None, &stamp)?;
    // The refined TS joins the SOURCE's pathway, if any — the same attach used everywhere.
    if let Some(pathway_id) = source.pathway_id {
        crate::commands::reactions::attach_job_to_pathway_conn(conn, &child.id, &pathway_id)?;
    }
    // The child DEFAULTS into the SOURCE's group, if any (ADR-019 group inherit): a refined
    // TS lands in the same folder as the job it came from — no manual re-filing. Copied
    // verbatim from the source's CURRENT group_id; an ungrouped source → an ungrouped child
    // (never a fabricated root). Orthogonal to the pathway attach above (ADR-019 Decision 5).
    if let Some(group_id) = source.group_id {
        conn.execute(
            "UPDATE jobs SET group_id = ?1 WHERE id = ?2",
            params![group_id, child.id],
        )?;
    }
    get_job_conn(conn, &child.id)
}

/// Create a NEB-TS child from a reactant + product pair (Phase 4.5 Stage E3a-1). MIRRORS
/// [`create_optts_job_conn`] but the child carries a SECOND file — the product end image
/// `product.xyz` the `%neb` block references. It travels as `aux_files_json` (a JSON
/// `{name: content}` map) and is materialized into the isolated job dir at RUN time
/// (`prepare_job_dir`), so the "one dir, created at run" invariant (rule #3) holds — no
/// pre-created draft dir. The **same-order guard** (reactant/product atom order) is
/// enforced in `buildNebInput` before this call, so a mismatched pair never reaches here.
///
/// Both endpoints must exist (referential integrity → `NotFound`, no child created). The
/// child joins the **reactant's** pathway (generic attach); its NEB role is derived from
/// its own `! NEB-TS` input. Nothing here is NEB-specific beyond the aux file — the create
/// path stays generic for reuse.
///
/// **Its geometry source (ADR-031 §4, D3)** is the reactant only: `job:<reactant>`, checked by
/// [`stamp_for`](crate::lineage::stamp_for) against the input's one inline `* xyz` block (the
/// reactant; the product travels as the aux file) within 1e-6 Å. That block is the user-editable
/// New Job buffer, so the comparison is what keeps the ref honest: an edited buffer gives an
/// Unrecorded stamp with the reason, and the NEB job is still created (D4). The product's job is
/// not recorded.
pub(crate) fn create_neb_job_conn(
    conn: &Connection,
    title: &str,
    inp_content: &str,
    product_xyz_content: &str,
    reactant_job_id: &str,
    product_job_id: &str,
) -> Result<Job, AppError> {
    // Both endpoints must exist (a clean NotFound instead of a dangling reference).
    let reactant = get_job_conn(conn, reactant_job_id)?;
    get_job_conn(conn, product_job_id)?;
    let claimed = SourceFrame::Final {}.claim(reactant_job_id);
    let stamp = crate::lineage::stamp_for(conn, &claimed, inp_content)?;
    let child = create_job_with_source_conn(conn, title, inp_content, None, None, &stamp)?;
    // The product end image travels as an aux file (rule #3: written into the isolated
    // dir at run, not here). BTreeMap → stable JSON key order.
    let aux = serde_json::json!({ "product.xyz": product_xyz_content }).to_string();
    conn.execute(
        "UPDATE jobs SET aux_files_json = ?1 WHERE id = ?2",
        params![aux, child.id],
    )?;
    // The NEB job joins the REACTANT's pathway, if any — the same attach used everywhere.
    if let Some(pathway_id) = reactant.pathway_id {
        crate::commands::reactions::attach_job_to_pathway_conn(conn, &child.id, &pathway_id)?;
    }
    // The child DEFAULTS into the REACTANT's group, if any (ADR-019 group inherit) — same
    // folder as the reactant it came from; ungrouped reactant → ungrouped child. Orthogonal
    // to the pathway attach above.
    if let Some(group_id) = reactant.group_id {
        conn.execute(
            "UPDATE jobs SET group_id = ?1 WHERE id = ?2",
            params![group_id, child.id],
        )?;
    }
    get_job_conn(conn, &child.id)
}

/// The element symbols of an ORCA input's inline `* xyz <c> <m> … *` block, in
/// order (`["C","C","H",…]`). Empty for an input with no inline block (e.g.
/// `* xyzfile …`). Used ONLY for the D2b element-list post-condition (rule #9):
/// a re-opt child must share the source ensemble's composition/order, or we refuse
/// to rank across mismatched atoms. Deliberately narrow — first whitespace token of
/// each row inside the block — not a coordinate parser.
fn element_symbols_from_input(input: &str) -> Vec<String> {
    let mut in_block = false;
    let mut elements = Vec::new();
    for line in input.lines() {
        let t = line.trim();
        if !in_block {
            // Opening marker: `* xyz …` (but not `* xyzfile …`, external geometry).
            if let Some(rest) = t.strip_prefix('*') {
                let kw = rest.trim().to_ascii_lowercase();
                if kw.starts_with("xyz") && !kw.starts_with("xyzfile") {
                    in_block = true;
                }
            }
            continue;
        }
        // Inside the block: a lone `*` closes it; otherwise the first token is the element.
        if t.starts_with('*') {
            break;
        }
        if let Some(sym) = t.split_whitespace().next() {
            elements.push(sym.to_string());
        }
    }
    elements
}

/// Whether an ORCA input requested a frequency calculation — a `Freq` (or `NumFreq`)
/// token on a `!` keyword line, case-insensitive, ignoring comments. Drives D2b's
/// mode detection (ΔG-mode iff every child requested Freq); NOT stored, derived from
/// the child's own input text (the "mode lives in the child input" decision, D2a).
fn input_requested_freq(input: &str) -> bool {
    input.lines().any(|line| {
        let code = line.split('#').next().unwrap_or("").trim();
        if !code.starts_with('!') {
            return false;
        }
        code.split_whitespace()
            .any(|tok| tok.eq_ignore_ascii_case("freq") || tok.eq_ignore_ascii_case("numfreq"))
    })
}

/// The method keyword of a re-opt child: the FIRST token on the `!` keyword line
/// (ignoring comments). `buildReoptInput` always emits `! <method> Opt [Freq] …`, so
/// the leading token is the composite/functional (`r2SCAN-3c`, …). Used only to label
/// the carried geometry's level in the UI (D3); `None` if there is no `!` line.
fn method_from_input(input: &str) -> Option<String> {
    input.lines().find_map(|line| {
        let code = line.split('#').next().unwrap_or("").trim();
        let rest = code.strip_prefix('!')?;
        rest.split_whitespace().next().map(str::to_string)
    })
}

/// One DFT re-opt child in a GOAT job's fan-out, as read back for the D2b aggregate.
/// Raw facts only — the TS side does the honest-or-absent weighting (one Boltzmann
/// implementation lives in `src/scene/ensemble.ts`, never a second one in Rust).
#[derive(Debug, Serialize)]
pub struct ReoptChild {
    /// 0-based conformer index in the source GOAT ensemble.
    pub source_conformer_index: i64,
    pub job_id: String,
    pub title: String,
    /// Job status string (`queued`/`running`/`completed`/`parsed`/`failed`/…).
    pub status: String,
    /// DFT electronic energy (Eh), `None` until the job's results are parsed.
    pub electronic_energy_eh: Option<f64>,
    /// Thermochemistry Gibbs free energy G (Eh), `None` unless Freq ran + parsed.
    pub gibbs_eh: Option<f64>,
    /// Imaginary-frequency count (Freq only). `Some(n>0)` ⇒ a saddle, not a minimum.
    pub imaginary_count: Option<i64>,
    /// This child's input requested `Freq` (mode detection is derived, not stored).
    pub freq_requested: bool,
    /// The method keyword (first `!`-line token), to label the carried geometry (D3).
    pub method: Option<String>,
    /// The child's `* xyz` element list differs from the source ensemble's — a
    /// composition mismatch (should be impossible by construction; surfaced loudly).
    pub element_mismatch: bool,
}

/// The DFT re-opt fan-out of ONE GOAT job, read back (Phase 4.5 Stage D unit D2b).
/// The set is DERIVED by `source_ensemble_job_id` (Fork 1, no table); the aggregate
/// is computed at read-time and never stored.
#[derive(Debug, Serialize)]
pub struct ReoptAggregate {
    pub source_job_id: String,
    pub children: Vec<ReoptChild>,
    /// Children whose input requested Freq (for TS mode detection: ΔG-mode iff all).
    pub freq_requested_count: usize,
    /// Some children requested Freq and some did not — a mixed set (D2a shouldn't
    /// produce this; the TS side refuses to pick a single mode when true).
    pub mode_inconsistent: bool,
}

/// Read a GOAT job's DFT re-opt children and their DFT energies (Phase 4.5 D2b).
/// Groups by `source_ensemble_job_id` (the derived set), LEFT JOINs `results` so a
/// child that hasn't parsed yet still appears (with `None` energies — never dropped,
/// rule #9 honest-or-absent). Returns raw per-child facts; the TS side re-ranks and
/// re-weights (reusing `boltzmannWeights`). Element-list post-condition: each child's
/// `* xyz` composition is compared to the source ensemble job's and a mismatch is
/// flagged (`element_mismatch`), never silently ranked across.
///
/// **A `lost` child that was retried automatically is superseded by its retry** (ADR-024 o29, Fork
/// B): the retry copies the ensemble linkage, and the lost child is left out here, so every count
/// (`children`, `freq_requested_count`, `mode_inconsistent`, the TS side's provisional) sees one row
/// per conformer and waits for the retry instead of counting the conformer failed. A deleted retry
/// makes the lost child reappear (as failed), which is correct.
fn read_conformer_reoptimization_conn(
    conn: &Connection,
    source_job_id: &str,
) -> Result<ReoptAggregate, AppError> {
    // The source ensemble job's composition (its `* xyz` element order) is the
    // reference every child must match. NotFound if the source is gone.
    let source = get_job_conn(conn, source_job_id)?;
    let source_elements = element_symbols_from_input(&source.input_content);

    let mut stmt = conn.prepare(
        "SELECT j.id, j.title, j.status, j.source_conformer_index, j.input_content, \
                r.final_energy_eh, r.free_energy_g_eh, r.imaginary_count \
         FROM jobs j LEFT JOIN results r ON r.job_id = j.id \
         WHERE j.source_ensemble_job_id = ?1 \
           AND NOT (j.status = 'lost' AND EXISTS (SELECT 1 FROM jobs rt WHERE rt.retry_of_job_id = j.id)) \
         ORDER BY j.source_conformer_index",
    )?;
    let rows = stmt.query_map(params![source_job_id], |r| {
        let input_content: String = r.get(4)?;
        Ok((
            r.get::<_, i64>(3)?,             // source_conformer_index
            r.get::<_, String>(0)?,          // id
            r.get::<_, String>(1)?,          // title
            r.get::<_, String>(2)?,          // status
            r.get::<_, Option<f64>>(5)?,     // final_energy_eh
            r.get::<_, Option<f64>>(6)?,     // free_energy_g_eh
            r.get::<_, Option<i64>>(7)?,     // imaginary_count
            input_content,
        ))
    })?;

    let mut children = Vec::new();
    let mut freq_requested_count = 0usize;
    let mut any_freq = false;
    let mut any_no_freq = false;
    for row in rows {
        let (idx, job_id, title, status, e_elec, g, imag, input_content) = row?;
        let freq_requested = input_requested_freq(&input_content);
        if freq_requested {
            freq_requested_count += 1;
            any_freq = true;
        } else {
            any_no_freq = true;
        }
        let element_mismatch = element_symbols_from_input(&input_content) != source_elements;
        let method = method_from_input(&input_content);
        children.push(ReoptChild {
            source_conformer_index: idx,
            job_id,
            title,
            status,
            electronic_energy_eh: e_elec,
            gibbs_eh: g,
            imaginary_count: imag,
            freq_requested,
            method,
            element_mismatch,
        });
    }

    Ok(ReoptAggregate {
        source_job_id: source_job_id.to_string(),
        children,
        freq_requested_count,
        mode_inconsistent: any_freq && any_no_freq,
    })
}

/// One partner of an automatic-retry link (ADR-024 o29): the job's id and title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetryPartner {
    pub id: String,
    pub title: String,
}

/// A job's automatic-retry links (ADR-024 o29 items 7–8), each `None` unless its job exists now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetryLinks {
    /// The job this one automatically retries — `jobs.retry_of_job_id`, **while that job exists** (the
    /// column has no FK, so a deleted original leaves a stale id that is never linked).
    pub retry_of: Option<RetryPartner>,
    /// The automatic retry of this job: the row whose `retry_of_job_id` names it (one probe on the
    /// `jobs_one_retry` index).
    pub retried_as: Option<RetryPartner>,
}

/// The retry links of job `id` ([`RetryLinks`]); [`AppError::NotFound`] for an unknown job. One read
/// for the job detail (`read_retry_links`) and MCP `get_job` (which serves the ids).
pub(crate) fn retry_links_conn(conn: &Connection, id: &str) -> Result<RetryLinks, AppError> {
    let retry_of_id: Option<String> = conn
        .query_row("SELECT retry_of_job_id FROM jobs WHERE id = ?1", params![id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    let partner = |sql: &str, key: &str| -> Result<Option<RetryPartner>, AppError> {
        Ok(conn
            .query_row(sql, params![key], |r| Ok(RetryPartner { id: r.get(0)?, title: r.get(1)? }))
            .optional()?)
    };
    let retry_of = match &retry_of_id {
        None => None,
        Some(of) => partner("SELECT id, title FROM jobs WHERE id = ?1", of)?,
    };
    let retried_as = partner("SELECT id, title FROM jobs WHERE retry_of_job_id = ?1", id)?;
    Ok(RetryLinks { retry_of, retried_as })
}

/// All jobs, newest first.
fn list_jobs_conn(conn: &Connection) -> Result<Vec<Job>, AppError> {
    let sql = format!("SELECT {} FROM jobs ORDER BY created_at DESC", Job::COLUMNS);
    let mut stmt = conn.prepare(&sql)?;
    let jobs = stmt
        .query_map([], Job::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(jobs)
}

/// A single job by id, or [`AppError::NotFound`].
pub(crate) fn get_job_conn(conn: &Connection, id: &str) -> Result<Job, AppError> {
    let sql = format!("SELECT {} FROM jobs WHERE id = ?1", Job::COLUMNS);
    conn.query_row(&sql, params![id], Job::from_row)
        .optional()?
        .ok_or_else(|| AppError::NotFound(format!("job {id}")))
}

/// The job `submit_job` acts on: job `id`, refused with [`AppError::Conflict`] while Claude is
/// submitting it (ADR-027 decision 5, [`refuse_while_mcp_submitting`]). The guard sits in the
/// command and not in the backends, because the MCP server's step B calls the backends on this
/// very job.
///
/// [`refuse_while_mcp_submitting`]: crate::mcp::steps::refuse_while_mcp_submitting
pub(crate) fn submittable_job_conn(conn: &Connection, id: &str) -> Result<Job, AppError> {
    let job = get_job_conn(conn, id)?;
    crate::mcp::steps::refuse_while_mcp_submitting(&job)?;
    Ok(job)
}

/// A job's pending cancel (schema v21, ADR-024 o22.2): when the user asked, and when a delivery
/// marked the send — UTC, laptop clock, only ever displayed. Both `None`: nothing pending. [`Job`]
/// carries the same two columns for the view (o22.14.5); this read takes only them, under the lock
/// of the read that acts (`Poller::live_remote`, the record and undo writes' re-reads).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PendingCancel {
    pub requested_at: Option<String>,
    pub sent_at: Option<String>,
}

/// Job `id`'s [`PendingCancel`], or [`AppError::NotFound`].
pub(crate) fn pending_cancel_conn(conn: &Connection, id: &str) -> Result<PendingCancel, AppError> {
    conn.query_row(
        "SELECT cancel_requested_at, cancel_sent_at FROM jobs WHERE id = ?1",
        params![id],
        |row| Ok(PendingCancel { requested_at: row.get(0)?, sent_at: row.get(1)? }),
    )
    .optional()?
    .ok_or_else(|| AppError::NotFound(format!("job {id}")))
}

/// Refuse a manual retry (`retry_remote_submit`, `retry_remote_fetch`) of a job whose cancel is
/// pending (ADR-024 o22.8): the user asked for the job to end, so retrying it first needs the
/// cancel undone. Made in the retry's own locked read — the in-flight guard alone does not express
/// it. A job that is gone has nothing pending; the retry's own read reports it.
pub(crate) fn refuse_while_cancel_pending(conn: &Connection, id: &str) -> Result<(), AppError> {
    match pending_cancel_conn(conn, id) {
        Ok(PendingCancel { requested_at: Some(at), .. }) => Err(AppError::Backend(format!(
            "job {id} has a cancel pending since {at}: undo the cancel first"
        ))),
        Ok(_) | Err(AppError::NotFound(_)) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Rename a job's display **title** (unit 3). Mirrors [`rename_group_conn`] but ADDS an
/// empty-title guard the group rename lacks: **"a job always has a non-empty display title"** is
/// a data-model invariant, so the refusal lives HERE, at the boundary that owns it (rule #9) —
/// a frontend-only guard is bypassable, and an MCP/programmatic rename must be held too. The
/// STORED value is the **trimmed** title; a title empty or whitespace-only after trimming is
/// REFUSED (`AppError::Backend`, the project's user-facing validation-refusal variant — the same
/// `move_group`'s cycle guard uses), never silently coerced (a naive `UPDATE` would store `""`,
/// break the row render, and make export's `slugify` fall back to `"job"` — identity conflation).
/// **NotFound-first:** a gone id refuses before the empty check.
///
/// **State-agnostic** (unlike delete): rename touches no `job_dir`, queue, or process — a running
/// job renames fine; title is metadata, NOT the ORCA input. **Non-retroactive:** a child that
/// baked `— <old title>` into its OWN title at create time keeps it (a create-time snapshot).
fn rename_job_conn(conn: &Connection, id: &str, title: &str) -> Result<Job, AppError> {
    // NotFound first — nothing is touched (not even validated) if the id is absent.
    get_job_conn(conn, id)?;
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(AppError::Backend("a job title cannot be empty".into()));
    }
    conn.execute("UPDATE jobs SET title = ?1 WHERE id = ?2", params![trimmed, id])?;
    get_job_conn(conn, id)
}

/// Delete a job from the database and return its isolated `job_dir` (or `None`)
/// for the caller to remove **after** the transaction commits (Phase 4.7.1).
///
/// Refuses a job Claude is submitting (`mcp_state = 'submitting'`, between step A and step C of
/// `create_job`): "Claude is submitting" ([`crate::mcp::steps::refuse_delete_while_mcp_submitting`]),
/// under the caller's `DbState` lock, so the check and the delete are one critical section. A job
/// a crash left in `submitting` stays undeletable until the MCP reconciliation clears it, on the
/// next acquisition of the MCP lock. This is the only function that deletes a `jobs` row.
///
/// Terminal-states-only: refuses a `Running`/`Queued` job ("cancel it first").
/// Terminating a live run is [`crate::local_backend::cancel`]'s job, never
/// delete's — there is no killpg in this path.
///
/// The FK cleanup runs in ONE transaction, in this exact order so any failure
/// rolls back whole. FK enforcement is **ON** in this build
/// (`SQLITE_DEFAULT_FOREIGN_KEYS=1`, measured — see the v14 note in `db.rs`), so
/// this cleanup is **required**, not hygiene: a raw `DELETE FROM jobs` would trip
/// a RESTRICT FK from a re-opt child or a reference row (the negative-control test
/// proves it).
///   1. NULL the re-opt link on any child that pointed at this job as its GOAT
///      source (`source_ensemble_job_id` / `source_conformer_index`) — the child
///      survives as a standalone job (jobs-survive).
///   2. DELETE this job's reaction-reference rows — the reaction survives, it just
///      loses this one reference (jobs-survive, the reaction side).
///   3. DELETE the job — this **cascades** to its `results` row
///      (`results.job_id … ON DELETE CASCADE`); never delete the results row by
///      hand, or the test can't tell the cascade fired.
/// `jobs.pathway_id` points OUT from this row and vanishes with it — no orphan,
/// no action.
pub(crate) fn delete_job_conn(conn: &Connection, id: &str) -> Result<Option<String>, AppError> {
    // Not-found first: nothing is touched if the id is absent (mirrors
    // delete_reaction_conn).
    let job = get_job_conn(conn, id)?;

    // Claude is between step A and step C for this job (ADR-027 M4): the row is the MCP server's
    // until step C records the outcome. Refused under the caller's lock — the check and the delete
    // are one critical section — and before anything is touched.
    crate::mcp::steps::refuse_delete_while_mcp_submitting(&job)?;

    // A remote job that is not terminal lives on its server: refused with the remote reason
    // (ADR-024 o item 2), before the local "cancel it first" below, which it cannot follow yet.
    crate::ssh_backend::refuse_if_remote_live(&job)?;

    // Terminal-states-only guard: refuse a live job; cancel it first.
    if matches!(job.status, JobStatus::Running | JobStatus::Queued) {
        return Err(AppError::Backend(format!(
            "job is running or queued — cancel it first (status: {})",
            job.status.as_str()
        )));
    }

    // One transaction (`unchecked_transaction` borrows the shared `&Connection`
    // held behind the DbState mutex — the caller owns the only handle). A failure
    // at any step rolls the whole delete back.
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE jobs SET source_ensemble_job_id = NULL, source_conformer_index = NULL \
         WHERE source_ensemble_job_id = ?1",
        params![id],
    )?;
    // Lineage (ADR-031 §6): a job derived from this one loses the id and keeps its ref (and note),
    // so its card still names what the source was ("джерело видалено"). The FK has no `ON DELETE`
    // action: a delete path that forgot this would fail on it (787), never keep a dangling id.
    tx.execute("UPDATE jobs SET source_job_id = NULL WHERE source_job_id = ?1", params![id])?;
    tx.execute(
        "DELETE FROM reaction_reference_jobs WHERE job_id = ?1",
        params![id],
    )?;
    tx.execute("DELETE FROM jobs WHERE id = ?1", params![id])?;
    tx.commit()?;

    Ok(job.job_dir)
}

/// Record the isolated job directory for a job (set once at submit time).
pub(crate) fn set_job_dir_conn(conn: &Connection, id: &str, job_dir: &str) -> Result<(), AppError> {
    conn.execute(
        "UPDATE jobs SET job_dir = ?1 WHERE id = ?2",
        params![job_dir, id],
    )?;
    Ok(())
}

/// Store extracted results (final SCF energy in Hartree, wall time in seconds).
/// Either may be `None` if extraction didn't find it.
pub(crate) fn set_job_results_conn(
    conn: &Connection,
    id: &str,
    energy: Option<f64>,
    wall_time: Option<f64>,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE jobs SET energy = ?1, wall_time = ?2 WHERE id = ?3",
        params![energy, wall_time, id],
    )?;
    Ok(())
}

/// Overwrite a job's energy from the **authoritative** parsed result (ADR-012),
/// leaving `wall_time` untouched. Called after a successful parse: the output.out
/// tail regex in [`set_job_results_conn`] is only a **live estimate** during a
/// run and misses the final energy on a large molecule (the last
/// `FINAL SINGLE POINT ENERGY` sits past the tail window — measured 164 KB on a
/// 33-atom Freq, unit 3.9 defect 2). `results.final_energy_eh`, read from
/// `.property.txt`, is the value the header/list must show.
pub(crate) fn set_job_energy_conn(conn: &Connection, id: &str, energy: f64) -> Result<(), AppError> {
    conn.execute(
        "UPDATE jobs SET energy = ?1 WHERE id = ?2",
        params![energy, id],
    )?;
    Ok(())
}

/// Terminal transition (`completed`/`failed`/`cancelled`): set status, stamp `completed_at`,
/// and store an optional `error_message`. Used by the LocalBackend when a run finishes and by the
/// remote poller's finalise. It also clears a pending cancel (`cancel_requested_at`,
/// `cancel_sent_at`) and a pending submit (`submit_pending_since`) **in the same statement**
/// (ADR-024 o22.2, o23.5): the v21/v22 CHECKs allow them only on a remote live (or queued) row, so
/// a terminal write that kept them would fail. Always cleared — a local row never holds them, so
/// this is a no-op there.
///
/// Then the job's real run times (ADR-024 o28 item 4): [`record_run_times_conn`] reads the row and its
/// laptop job dir and writes the pair, in the caller's connection or transaction. It never fails this
/// write (a failure leaves the pair unchanged and is logged).
pub(crate) fn finalize_job_conn(
    conn: &Connection,
    id: &str,
    status: JobStatus,
    error_message: Option<&str>,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE jobs SET status = ?1, completed_at = datetime('now'), error_message = ?2, \
         cancel_requested_at = NULL, cancel_sent_at = NULL, submit_pending_since = NULL \
         WHERE id = ?3",
        params![status.as_str(), error_message, id],
    )?;
    record_run_times_conn(conn, id);
    Ok(())
}

/// Record a **results parse** failure on a job that otherwise completed fine. The
/// status stays `completed` (the calculation ran; only our parse of it did not) —
/// this only surfaces the reason in the UI. Distinct from a `failed` calculation.
pub(crate) fn set_job_parse_error_conn(
    conn: &Connection,
    id: &str,
    message: &str,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE jobs SET error_message = ?1 WHERE id = ?2",
        params![message, id],
    )?;
    Ok(())
}

/// Transition a job to `status`, stamping the matching timestamp:
/// `started_at` on entering `running`, `completed_at` on a terminal state (`completed`, `failed`,
/// `cancelled`, `lost`) — and on a terminal state the job's real run times too
/// ([`record_run_times_conn`], ADR-024 o28 item 4; it never fails this write).
pub(crate) fn update_job_status_conn(conn: &Connection, id: &str, status: &str) -> Result<(), AppError> {
    let status = JobStatus::from_db(status)?;
    let affected = match status {
        JobStatus::Running => conn.execute(
            "UPDATE jobs SET status = ?1, started_at = datetime('now') WHERE id = ?2",
            params![status.as_str(), id],
        )?,
        // `lost` is terminal like the others (o25.1): the poller writes it through
        // `finalize_job_conn`, and this arm stamps `completed_at` the same way.
        JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled | JobStatus::Lost => {
            let affected = conn.execute(
                "UPDATE jobs SET status = ?1, completed_at = datetime('now') WHERE id = ?2",
                params![status.as_str(), id],
            )?;
            record_run_times_conn(conn, id);
            affected
        }
        // `parsed` is post-`completed`; completed_at is already stamped, so only
        // the status advances.
        JobStatus::Parsed => conn.execute(
            "UPDATE jobs SET status = ?1 WHERE id = ?2",
            params![status.as_str(), id],
        )?,
        // `cancelling` is not terminal and starts nothing, so it stamps nothing. No local
        // writer sets it (it is remote-only, the v21 CHECK); the arm exists for exhaustiveness.
        JobStatus::Draft | JobStatus::Queued | JobStatus::Cancelling => conn.execute(
            "UPDATE jobs SET status = ?1 WHERE id = ?2",
            params![status.as_str(), id],
        )?,
    };
    if affected == 0 {
        return Err(AppError::NotFound(format!("job {id}")));
    }
    Ok(())
}

// --- Tauri commands ---------------------------------------------------------

#[tauri::command]
pub fn create_job(
    db: State<'_, DbState>,
    title: String,
    input_content: String,
    scene_json: Option<String>,
    scene_log_json: Option<String>,
) -> Result<Job, AppError> {
    let conn = db.lock()?;
    create_job_conn(
        &conn,
        &title,
        &input_content,
        scene_json.as_deref(),
        scene_log_json.as_deref(),
    )
}

#[tauri::command]
pub fn list_jobs(db: State<'_, DbState>) -> Result<Vec<Job>, AppError> {
    let conn = db.lock()?;
    list_jobs_conn(&conn)
}

/// Create ONE DFT re-opt child of a GOAT conformer, tagged back to its source
/// ensemble job + conformer index (Phase 4.5 Stage D unit D2a). The child is
/// created as a `draft`; the caller then `submit_job`s it into the sequential
/// queue (concurrency 1). `input_content` is built + charge-checked by the TS
/// `buildReoptInput` before this call. Create-boundary post-condition (rule #9):
/// the source ensemble job must still exist — otherwise `NotFound`, and no child
/// is created (referential integrity; the jobs-survive rule works the other way —
/// deleting the source would null this link, never cascade). The returned `Job` carries the
/// checked `job:<ensemble>/goat:<index>` stamp (ADR-031 §4).
#[tauri::command]
pub fn create_reopt_job(
    db: State<'_, DbState>,
    source_ensemble_job_id: String,
    source_conformer_index: i64,
    title: String,
    input_content: String,
) -> Result<Job, AppError> {
    let conn = db.lock()?;
    // The source must exist (a clean NotFound instead of a dangling FK).
    get_job_conn(&conn, &source_ensemble_job_id)?;
    create_reopt_job_conn(
        &conn,
        &title,
        &input_content,
        &source_ensemble_job_id,
        source_conformer_index,
    )
}

/// Create ONE OptTS-refinement child of a TS guess (Phase 4.5 Stage E1a, ADR-020). The child is
/// created as a `draft`; the caller then `submit_job`s it into the sequential queue.
/// `input_content` is built + charge/Scan-checked by the TS `buildOptTSInput` before this call.
/// **Source-agnostic:** `source_job_id` is any job (a scan, a 2D surface, a NEB, a TS with Freq).
/// `source_frame` (invoke key `sourceFrame`, **required**) names the frame of it the seed came from
/// (ADR-031 §4); the returned `Job` carries the checked stamp (`source_ref`/`source_job_id`, or the
/// `source_note` saying why it is unrecorded). Create-boundary post-condition (rule #9): the source
/// job must still exist — otherwise `NotFound`, and no child is created. If the source is on a
/// pathway, the TS joins it.
#[tauri::command]
pub fn create_optts_job(
    db: State<'_, DbState>,
    source_job_id: String,
    source_frame: SourceFrame,
    title: String,
    input_content: String,
) -> Result<Job, AppError> {
    let conn = db.lock()?;
    create_optts_job_conn(&conn, &title, &input_content, &source_job_id, &source_frame)
}

/// Create ONE NEB-TS child from a reactant + product pair (Phase 4.5 Stage E3a-1). The
/// child is a `draft`; the caller then `submit_job`s it. `inp_content` (with the `%neb`
/// block) and `product_xyz_content` are built + same-order/charge-checked by the frontend
/// `buildNebInput` before this call. Both endpoint jobs must still exist (→ `NotFound`). The
/// returned `Job` carries the reactant stamp (ADR-031 D3).
#[tauri::command]
pub fn create_neb_job(
    db: State<'_, DbState>,
    reactant_job_id: String,
    product_job_id: String,
    title: String,
    inp_content: String,
    product_xyz_content: String,
) -> Result<Job, AppError> {
    let conn = db.lock()?;
    create_neb_job_conn(
        &conn,
        &title,
        &inp_content,
        &product_xyz_content,
        &reactant_job_id,
        &product_job_id,
    )
}

/// A job's automatic-retry links for its detail (ADR-024 o29 item 8): the original it retries and its
/// retry, each only while that job exists ([`retry_links_conn`]).
#[tauri::command]
pub fn read_retry_links(db: State<'_, DbState>, id: String) -> Result<RetryLinks, AppError> {
    let conn = db.lock()?;
    retry_links_conn(&conn, &id)
}

/// Read a GOAT job's DFT re-opt fan-out for the D2b aggregate view: the derived set
/// of children (by `source_ensemble_job_id`), each with its status + parsed DFT
/// electronic energy / Gibbs G / imaginary count. Raw facts — the TS side re-ranks
/// and re-weights (reusing `boltzmannWeights`), applies honest-or-absent, and labels
/// ΔG vs ΔE. Read-time only; nothing is stored.
#[tauri::command]
pub fn read_conformer_reoptimization(
    db: State<'_, DbState>,
    source_job_id: String,
) -> Result<ReoptAggregate, AppError> {
    let conn = db.lock()?;
    read_conformer_reoptimization_conn(&conn, &source_job_id)
}

#[tauri::command]
pub fn get_job(db: State<'_, DbState>, id: String) -> Result<Job, AppError> {
    let conn = db.lock()?;
    get_job_conn(&conn, &id)
}

/// Rename a job's display title (unit 3). Trims + refuses an empty result; `NotFound` if the id
/// is gone. State-agnostic (a running job renames fine); no `job_dir`/fs touch.
#[tauri::command]
pub fn rename_job(db: State<'_, DbState>, id: String, title: String) -> Result<Job, AppError> {
    let conn = db.lock()?;
    rename_job_conn(&conn, &id, &title)
}

/// The parsed `.property.txt` results for a job (the full structure, incl. per-atom
/// arrays with their element order), or `None` if the job has none yet.
#[tauri::command]
pub fn read_job_results(
    db: State<'_, DbState>,
    id: String,
) -> Result<Option<crate::results::ParsedResults>, AppError> {
    let conn = db.lock()?;
    crate::results::read_job_results(&conn, &id)
}

/// Re-run the authoritative results parse on a finished job (the job detail's "Re-parse results"
/// button — offered for a `completed` job whose parse previously failed, e.g. after a parser fix
/// landed). Idempotent: it runs the same [`crate::results::parse_and_store`] the post-completion
/// parse uses, through the one re-parse core shared with the bulk re-parse,
/// [`crate::commands::reparse::reparse_one_conn`]: `Parsed` → `parsed`, the authoritative energy
/// written and the stale results-parse failure line retired; `ParseFailed` → stays `completed`, that
/// line replaced; `NoArtifact` (a job type now routed past the single-structure parse, e.g.
/// SOLVATOR) → `completed` with the line retired. Any other text of the message (the remote
/// ended-first note) is kept. A `parsed` job whose re-parse fails is not downgraded (the core's rule). Returns the reloaded job so the UI reflects the new status and
/// error in one round-trip.
#[tauri::command]
pub fn reparse_job(db: State<'_, DbState>, job_id: String) -> Result<Job, AppError> {
    let conn = db.lock()?;
    reparse_job_conn(&conn, &job_id)
}

/// The testable core of [`reparse_job`] (thin-wrapper convention, top of this file): the shared
/// re-parse core, then the reloaded record.
pub(crate) fn reparse_job_conn(conn: &Connection, job_id: &str) -> Result<Job, AppError> {
    crate::commands::reparse::reparse_one_conn(conn, job_id)?;
    get_job_conn(conn, job_id)
}

/// The per-point geometries of a relaxed scan (`input.NNN.xyz`), in point order,
/// for the profile viewer's click-to-view (Phase 4.5 B2). `None` for a non-scan job.
/// Reads the point files whole (small, rule #5); writes nothing (rule #3).
#[tauri::command]
pub fn read_scan_geometries(
    db: State<'_, DbState>,
    id: String,
) -> Result<Option<Vec<crate::results::ScanGeometry>>, AppError> {
    let conn = db.lock()?;
    let job_dir = get_job_conn(&conn, &id)?.job_dir;
    crate::results::read_scan_geometries(&conn, &id, job_dir.as_deref())
}

/// A 2D relaxed-surface scan (Stage 4b): the `input.relaxscanact.dat` text + the per-node
/// point geometries in row order. Gated on the `.dat` existing (NOT `results.scan` — a 2D
/// scan has none); `None` for a non-scan / not-yet-run job. Reads whole (small, rule #5);
/// writes nothing (rule #3). Sibling of `read_scan_geometries` — does NOT change it.
#[tauri::command]
pub fn read_scan_surface(
    db: State<'_, DbState>,
    id: String,
) -> Result<Option<crate::results::ScanSurface2d>, AppError> {
    let conn = db.lock()?;
    let job_dir = get_job_conn(&conn, &id)?.job_dir;
    crate::results::read_scan_surface(job_dir.as_deref())
}

/// The converged NEB MEP band image geometries (`input_MEP_trj.xyz`), in MEP order,
/// for the band viewer's 3D stepper (N3). `None` for a non-NEB job or when the MEP
/// file is absent. Reads the multi-frame file whole (small, rule #5); writes nothing
/// (rule #3).
#[tauri::command]
pub fn read_neb_geometries(
    db: State<'_, DbState>,
    id: String,
) -> Result<Option<Vec<crate::results::NebImageGeometry>>, AppError> {
    let conn = db.lock()?;
    let job_dir = get_job_conn(&conn, &id)?.job_dir;
    crate::results::read_neb_geometries(&conn, &id, job_dir.as_deref())
}

/// Submit a draft job to the run target chosen next to Submit (ADR-024 o item 5), dispatched
/// through [`Backend::for_submit`]:
/// - `target` absent/`null` → this machine: the [`LocalBackend`] queues the job and starts it if
///   the slot is free; the run proceeds on a background thread. Answers `null`, as before the
///   target existed; the `job:log`/`job:status` events are the local run's own.
/// - `target` = a server profile id → `commands::remote_jobs::submit_to_server`: the whole remote
///   submit sequence off the IPC thread, under the job's in-flight guard, answering the attempt
///   (outcome, `%pal` alignment and its notice).
///
/// Before either arm, the job is read through [`submittable_job_conn`]: a job Claude is submitting
/// (ADR-027 decision 5, `mcp_state` set) is refused on both arms. Under the same lock, an MCP draft
/// is refused on any target but the one Claude assembled it for, when it predates stored targets,
/// and when its stored profile is gone ([`refuse_off_target_conn`], ADR-027 M4c amendment, item 3);
/// a user draft passes as before.
///
/// Async so the remote arm can await its blocking task; the local arm awaits nothing.
///
/// [`refuse_off_target_conn`]: crate::mcp::steps::refuse_off_target_conn
#[tauri::command]
pub async fn submit_job(
    app: tauri::AppHandle,
    id: String,
    target: Option<String>,
) -> Result<Option<SubmitResponse>, AppError> {
    let job = {
        let db = app.state::<DbState>();
        let conn = db.lock()?;
        let job = submittable_job_conn(&conn, &id)?;
        crate::mcp::steps::refuse_off_target_conn(&conn, &job, target.as_deref())?;
        job
    };
    match Backend::for_submit(app.clone(), target) {
        Backend::Local(local) => {
            local.submit(&job)?;
            Ok(None)
        }
        Backend::Ssh(ssh) => crate::commands::remote_jobs::submit_to_server(app, id, ssh).await.map(Some),
    }
}

/// Cancel a job (ADR-024 o22.3, o22.14.7): the thin `AppHandle` shell over [`cancel_one_job`] (the
/// app's poller and [`cancel_job_core`]), run off the IPC thread in `spawn_blocking` — a delivery
/// makes ssh calls that can take a minute.
///
/// **Not** `guarded_blocking`: the core claims the job's in-flight guard itself — `try_acquire` on
/// the remote path (a busy job leaves the cancel pending), `acquire` on the local one (a busy job is
/// refused) — so a guard claimed here would turn every remote cancel into `Pending` and every local
/// one into a conflict. The behaviour is tested on the core; this body is source-pinned. A local job
/// answers `{"result":"dispatched"}` after `local_backend::cancel` (killpg + cwd sweep, the terminal
/// `job:status`).
#[tauri::command]
pub async fn cancel_job(app: tauri::AppHandle, id: String) -> Result<CancelResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || cancel_one_job(&app, &id))
        .await
        .map_err(|e| AppError::Backend(format!("cancel of job: the background task failed: {e}")))?
}

/// The per-job body of Anton's Cancel: [`cancel_job_core`] with the app's poller
/// (`poller::app::with_poller`) and the shared [`dispatch_cancel`]. Blocking (a delivery makes ssh
/// calls): callers run it on the blocking pool. Shared by [`cancel_job`] and "Cancel Claude's jobs"
/// (`commands::mcp::mcp_cancel_claude_jobs`, ADR-027 M4 amendment, item 3), so the two cannot drift.
pub(crate) fn cancel_one_job(app: &tauri::AppHandle, id: &str) -> Result<CancelResult, AppError> {
    crate::poller::app::with_poller(app, |poller| cancel_job_core(poller, id, |job| dispatch_cancel(app, job)))
}

/// The guarded path's `dispatch` in the app: the cancel of the backend the job belongs to, keyed on
/// the job the core read (`Backend::for_job`). Shared by [`cancel_job`] and MCP's `cancel_job`
/// (`mcp::server::wiring::AppCancelWorld`), so both cancel through the same code.
pub(crate) fn dispatch_cancel(app: &tauri::AppHandle, job: Job) -> Result<(), AppError> {
    Backend::for_job(app.clone(), &job)?.cancel(&JobHandle(job.id.clone()))
}

/// Undo a pending remote cancel (ADR-024 o22.3, o22.14.7): [`revoke_cancel_core`] with the app's
/// poller state. No guard and no ssh — one locked write — so it is never refused for a busy poller.
#[tauri::command]
pub fn undo_cancel(app: tauri::AppHandle, id: String) -> Result<UndoResult, AppError> {
    crate::poller::app::with_poller(&app, |poller| revoke_cancel_core(poller.db, poller.memory, poller.remote, poller.sink, &id))
}

// --- Remote cancel: record, deliver, undo (ADR-024 o22.3, unit 5.4a) ---------------------------
//
// The `AppHandle`-free cores of `cancel_job` (run in `spawn_blocking`: a delivery makes ssh calls)
// and `undo_cancel`. **Every write of `cancel_requested_at` / `cancel_sent_at` emits `job:status`**
// for its job once the write's lock is released (o22.14.5): the record write and Undo here, the
// mark, the ended-first and the delivered writes in `poller::cancel`, the terminal and `cancelling`
// writes in the poller. The view's row then shows the pending cancel without waiting for a status
// change.

/// What a Cancel did (ADR-024 o22.3): `{ "result": "<snake_case>", … }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum CancelResult {
    /// The cancel is recorded (`already_pending`: it already was, and this click is the manual
    /// retry) and a delivery ran now, holding the job's guard; `step` is what it did
    /// ([`Poller::deliver_cancel`](crate::poller::Poller::deliver_cancel)).
    Delivered { already_pending: bool, step: crate::poller::StatusStep },
    /// The cancel is recorded, and another operation holds the job (a poller step, a fetch): the
    /// poller delivers it at the job's next status step. Never refused for being busy.
    Pending { already_pending: bool },
    /// The job is `cancelling`: the cancel is already on the server, and this click is the manual
    /// sweep retry (o22.12.1) — no request is recorded (so no Undo), the sweep bound restarts, and
    /// the next status step sweeps again.
    AlreadyOnServer,
    /// The job stopped being a remote job in `queued`/`running` before the cancel could be recorded
    /// (the server's verdict landed first): nothing was recorded.
    MovedOn { status: JobStatus },
    /// Not a live remote job: o21's guarded local path dispatched it to its backend's cancel.
    Dispatched,
}

/// What Undo did (ADR-024 o22.3): `"undone"`, `"send_marked"` or `"nothing_pending"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UndoResult {
    /// The pending cancel is gone; nothing was sent.
    Undone,
    /// Refused: the cancel may already be on the server — a delivery has marked the send, or the
    /// job is `cancelling` (o22.12.1's belt: such a row never holds a request, and if it ever did,
    /// Undo would not clear it).
    SendMarked,
    /// No cancel is pending (never asked, delivered, or the job ended).
    NothingPending,
}

/// The one write that records a remote cancel (o22.3 step 1): atomic, and only on a remote job in
/// `queued`/`running` with nothing pending yet (o22.12.1: a `cancelling` job's cancel is already on
/// the server, so it never holds a request). A draft (no coordinates) or a local job never matches,
/// whatever routed it here; the v21 CHECK would refuse it anyway.
const RECORD_CANCEL_SQL: &str = "UPDATE jobs SET cancel_requested_at = datetime('now') \
     WHERE id = ?1 AND remote_host IS NOT NULL AND status IN ('queued', 'running') \
     AND cancel_requested_at IS NULL";

/// What the record write found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Intent {
    /// Written; `status` is the row's (unchanged) status, for the `job:status` the write owes.
    Recorded { status: JobStatus },
    AlreadyPending,
    /// A remote `cancelling` job: nothing recorded (o22.12.1).
    OnServer,
    MovedOn(JobStatus),
}

/// Cancel job `id` (ADR-024 o22.3), the body of [`cancel_job`]:
/// 1. **one locked pre-read** of the row (o21's pre-check, which now routes instead of refusing);
/// 2. a remote job in `queued`/`running`/`cancelling` → [`record_then_deliver`]: the cancel is
///    recorded **without the guard**, then delivered now if the guard is free, else left pending; a
///    `cancelling` job records nothing and is `AlreadyOnServer` (o22.12.1);
/// 3. any other job (local, draft, terminal) → [`cancel_guarded_or_record`], o21's guarded path.
///
/// `dispatch` is the backend's cancel for the guarded path (`Backend::for_job(..).cancel`). No path
/// removes the job's remote record (o22.11.1): a delivery applies its step like any step.
pub(crate) fn cancel_job_core(
    poller: &crate::poller::Poller<'_>,
    id: &str,
    dispatch: impl FnOnce(Job) -> Result<(), AppError>,
) -> Result<CancelResult, AppError> {
    let job = {
        let conn = poller.db.lock()?;
        get_job_conn(&conn, id)?
    };
    if crate::ssh_backend::is_remote_live(&job) {
        return record_then_deliver(poller, id, None);
    }
    cancel_guarded_or_record(poller, id, dispatch)
}

/// o21's guarded path for a job the pre-read did not find remote-live: claim the guard (a busy job
/// is refused — o15.1's race), read the row again, and dispatch it with the guard held. If that
/// read finds a remote-live row — a remote submit persisted the draft between the two reads — the
/// cancel goes **once** to the record path, with the guard it already holds (o22.3, L3), instead
/// of dispatching a stale local cancel. The record path never comes back here.
pub(crate) fn cancel_guarded_or_record(
    poller: &crate::poller::Poller<'_>,
    id: &str,
    dispatch: impl FnOnce(Job) -> Result<(), AppError>,
) -> Result<CancelResult, AppError> {
    let guard = poller.in_flight.acquire(id)?;
    let job = {
        let conn = poller.db.lock()?;
        get_job_conn(&conn, id)?
    };
    if crate::ssh_backend::is_remote_live(&job) {
        return record_then_deliver(poller, id, Some(guard));
    }
    dispatch(job)?;
    Ok(CancelResult::Dispatched)
}

/// o22.3 steps 1–3: record the cancel (one atomic write, no guard; its `job:status` after the lock)
/// — on a `cancelling` job record nothing and restart the sweep bound instead (o22.12.1) — restart
/// the re-send bound (a click is the manual retry, o22.4.5), refresh the record's bounds
/// (o22.14.3), then deliver with `held` or a guard claimed **without waiting** — a busy job leaves
/// the cancel pending for the poller, never a conflict. The database lock is released before the
/// claim and before any ssh call.
fn record_then_deliver(
    poller: &crate::poller::Poller<'_>,
    id: &str,
    held: Option<crate::in_flight::InFlightGuard>,
) -> Result<CancelResult, AppError> {
    let already_pending = match record_intent(poller.db, id)? {
        Intent::Recorded { status } => {
            poller.sink.status(id, status);
            false
        }
        Intent::AlreadyPending => true,
        Intent::OnServer => {
            poller.memory.restart_sweeps(id);
            poller.remote.refresh_bounds(id, poller.memory, poller.sink);
            return Ok(CancelResult::AlreadyOnServer);
        }
        Intent::MovedOn(status) => return Ok(CancelResult::MovedOn { status }),
    };
    poller.memory.clear_cancel_failures(id);
    poller.remote.refresh_bounds(id, poller.memory, poller.sink);
    let Some(guard) = held.or_else(|| poller.in_flight.try_acquire(id)) else {
        return Ok(CancelResult::Pending { already_pending });
    };
    let step = poller.deliver_and_record(&guard)?;
    Ok(CancelResult::Delivered { already_pending, step })
}

/// [`RECORD_CANCEL_SQL`] under one lock; on 0 rows, the same lock's re-read says why. A write
/// (1 row) reads the row's status in the same lock, for the caller's `job:status`.
pub(crate) fn record_intent(db: &DbState, id: &str) -> Result<Intent, AppError> {
    let conn = db.lock()?;
    if conn.execute(RECORD_CANCEL_SQL, params![id])? == 1 {
        return Ok(Intent::Recorded { status: get_job_conn(&conn, id)?.status });
    }
    let job = get_job_conn(&conn, id)?;
    let pending = pending_cancel_conn(&conn, id)?;
    Ok(if job.is_remote() && job.status == JobStatus::Cancelling {
        Intent::OnServer
    } else if crate::ssh_backend::is_remote_live(&job) && pending.requested_at.is_some() {
        Intent::AlreadyPending
    } else {
        Intent::MovedOn(job.status)
    })
}

/// Undo a pending cancel (ADR-024 o22.3), the body of [`undo_cancel`]: one atomic write that clears
/// `cancel_requested_at` only while the send is **not marked** and the job is `queued`/`running`
/// (o22.12.1's belt: a `cancelling` job's cancel is on the server), and **no guard**, so it is never
/// refused for a busy poller.
/// Sound against a delivery because the delivery marks the send under the lock, re-checking the
/// request, before it spawns `cancel.sh` (o22.4.5): an Undo that lands first wins and nothing is
/// sent; one that comes after the mark is refused. On 0 rows, the same lock's re-read says why.
///
/// `Undone` also restarts the re-send bound (o22.14.3, round 1 L3: a stopped cancel that is undone
/// starts afresh) and, once the lock is released, emits `job:status` (o22.14.5) and refreshes the
/// record's bounds (o22.14.3) — the lock order is DB, released, then R before M.
pub(crate) fn revoke_cancel_core(
    db: &DbState,
    memory: &crate::poller::plan::PollerMemory,
    remote: &crate::poller::remote_state::RemoteStates,
    sink: &dyn crate::poller::PollerSink,
    id: &str,
) -> Result<UndoResult, AppError> {
    let status = {
        let conn = db.lock()?;
        let undone = conn.execute(
            "UPDATE jobs SET cancel_requested_at = NULL \
             WHERE id = ?1 AND cancel_requested_at IS NOT NULL AND cancel_sent_at IS NULL \
             AND status IN ('queued', 'running')",
            params![id],
        )?;
        let status = get_job_conn(&conn, id)?.status;
        if undone == 0 {
            return Ok(match pending_cancel_conn(&conn, id)? {
                PendingCancel { sent_at: Some(_), .. } => UndoResult::SendMarked,
                PendingCancel { requested_at: Some(_), .. } if status == JobStatus::Cancelling => UndoResult::SendMarked,
                _ => UndoResult::NothingPending,
            });
        }
        status
    };
    memory.clear_cancel_failures(id);
    sink.status(id, status);
    remote.refresh_bounds(id, memory, sink);
    Ok(UndoResult::Undone)
}

/// Delete a job (Phase 4.7.1): its DB row (with FK cleanup; `results` cascade) and,
/// **guarded**, its isolated `job_dir`. Terminal-states-only — a running/queued job
/// is refused (cancel it first). The DB row is deleted first (under the lock); only
/// then, and only if a `job_dir` was recorded, is the directory removed — and that
/// removal is itself guarded to `data_dir/jobs/` (see
/// [`crate::local_backend::remove_job_dir`]).
///
/// It claims the job's in-flight guard first and refuses a busy job (ADR-024 o15.2): the poller's
/// status step writes to a remote job up to and after its terminal transition, so a delete must not
/// interleave with it.
#[tauri::command]
pub fn delete_job(app: tauri::AppHandle, id: String) -> Result<(), AppError> {
    let job_dir = delete_job_guarded(
        &app.state::<InFlight>(),
        &app.state::<DbState>(),
        &app.state::<crate::poller::live_log::LiveLog>(),
        &app.state::<crate::poller::plan::PollerMemory>(),
        &id,
    )?;
    if let Some(dir) = job_dir {
        crate::local_backend::remove_job_dir(&app, &dir);
    }
    Ok(())
}

/// The `AppHandle`-free body of [`delete_job`]: claim the in-flight guard (a busy job is refused),
/// delete the row under one lock ([`delete_job_conn`]), then drop the job's live-log state and the
/// poller's memory of it (the next tick's sweep would too; dropping here also discards a log poll
/// still in flight). Returns the recorded job dir.
pub(crate) fn delete_job_guarded(
    in_flight: &InFlight,
    db: &DbState,
    live: &crate::poller::live_log::LiveLog,
    memory: &crate::poller::plan::PollerMemory,
    id: &str,
) -> Result<Option<String>, AppError> {
    let _in_flight = in_flight.acquire(id)?;
    let job_dir = {
        let conn = db.lock()?;
        delete_job_conn(&conn, id)?
    };
    live.drop_state(id);
    memory.forget(id);
    Ok(job_dir)
}

/// Pause the sequential queue: the running job finishes, but no queued job
/// starts until [`resume_queue`].
#[tauri::command]
pub fn pause_queue(app: tauri::AppHandle) -> Result<(), AppError> {
    crate::local_backend::set_paused(&app, true);
    Ok(())
}

/// Resume the queue and immediately pull the next queued job if the slot is free.
#[tauri::command]
pub fn resume_queue(app: tauri::AppHandle) -> Result<(), AppError> {
    crate::local_backend::set_paused(&app, false);
    Ok(())
}

/// Whether the queue is currently paused.
#[tauri::command]
pub fn is_queue_paused(app: tauri::AppHandle) -> Result<bool, AppError> {
    Ok(crate::local_backend::is_paused(&app))
}

/// Max lines returned by [`read_job_output`] (also the default when `tail_lines`
/// is omitted). Bounds both the read and the payload for Phase 1.
const OUTPUT_LINE_CAP: usize = 10_000;

/// Read a job's `output.out` for the log console. Returns the last `tail_lines`
/// lines (default/cap [`OUTPUT_LINE_CAP`]). Returns an empty vec — not an error —
/// when the job has no directory yet or hasn't produced output.
#[tauri::command]
pub fn read_job_output(
    db: State<'_, DbState>,
    id: String,
    tail_lines: Option<usize>,
) -> Result<Vec<String>, AppError> {
    let job_dir = {
        let conn = db.lock()?;
        get_job_conn(&conn, &id)?.job_dir
    };
    let Some(job_dir) = job_dir else {
        return Ok(Vec::new());
    };
    let out_path = std::path::Path::new(&job_dir).join("output.out");
    if !out_path.exists() {
        return Ok(Vec::new());
    }
    let max_lines = tail_lines.map_or(OUTPUT_LINE_CAP, |n| n.min(OUTPUT_LINE_CAP));
    Ok(crate::local_backend::read_tail_lines(&out_path, max_lines)?)
}

/// The solvated cluster of a SOLVATOR job, for DISPLAY only (W1-S): `input.solvator.xyz` (Å) when
/// present, else the last `$Geometry` of `input.property.txt` (Bohr → Å), with the solute prefix
/// checked against the job input (`parse::solvator`). `None` for a non-SOLVATOR job or a dir
/// holding neither file; a post-condition failure is a named error. Stores nothing, writes nothing
/// (rule #3). The DB lock is released before the file read, like `read_job_ensemble`.
#[tauri::command]
pub fn read_solvator_cluster(
    db: State<'_, DbState>,
    id: String,
) -> Result<Option<crate::parse::solvator::SolvatorCluster>, AppError> {
    let job = {
        let conn = db.lock()?;
        get_job_conn(&conn, &id)?
    };
    crate::results::read_solvator_cluster(&job.input_content, job.job_dir.as_deref())
}

/// Max size of a GOAT ensemble file we'll read whole. The ensemble is a
/// multi-frame xyz of ONE (small) fragment — kilobytes in practice — so reading
/// it fully is fine (unlike `output.out`, domain rule #5). Cap defensively so a
/// pathological file can't blow up the IPC payload.
const MAX_ENSEMBLE_BYTES: u64 = 8 * 1024 * 1024;

/// Read a GOAT job's conformer ensemble (`input.finalensemble.xyz`, the file
/// name GOAT derives from `input.inp` — see `wiki/orca/goat.md`). Returns an
/// empty string (not an error) when the job has no dir, hasn't produced the file,
/// or it isn't a GOAT run. Read lazily by `JobDetailScreen` on a completed job.
#[tauri::command]
pub fn read_job_ensemble(db: State<'_, DbState>, id: String) -> Result<String, AppError> {
    let job_dir = {
        let conn = db.lock()?;
        get_job_conn(&conn, &id)?.job_dir
    };
    read_ensemble_text(&id, job_dir.as_deref())
}

/// The core of [`read_job_ensemble`], shared with the MCP source resolver (`job:<id>/goat:<k>`):
/// the ensemble text of job `id` in `job_dir`, or empty when there is no dir or no file.
pub(crate) fn read_ensemble_text(id: &str, job_dir: Option<&str>) -> Result<String, AppError> {
    let Some(job_dir) = job_dir else {
        return Ok(String::new());
    };
    let path = std::path::Path::new(job_dir).join("input.finalensemble.xyz");
    if !path.exists() {
        return Ok(String::new());
    }
    if std::fs::metadata(&path)?.len() > MAX_ENSEMBLE_BYTES {
        return Err(AppError::Internal(format!(
            "ensemble file for job {id} is unexpectedly large (> {MAX_ENSEMBLE_BYTES} bytes)"
        )));
    }
    Ok(std::fs::read_to_string(&path)?)
}

/// Max lines handed to the Monaco output viewer. An ORCA output can reach
/// hundreds of MB; neither the IPC payload nor the editor model should carry
/// that. ~300k lines ≈ 30 MB — a comfortable ceiling for the viewer.
const MAX_VIEWER_LINES: usize = 300_000;

/// Full output for the Monaco-based viewer. Capped by line count: when capped we
/// keep the **tail** (that's where the interesting end of a run is) and report
/// `first_line_no` so the viewer can display absolute file line numbers and map
/// search hits correctly.
#[derive(Serialize)]
pub struct OutputContent {
    pub content: String,
    /// 1-indexed file line number of the first line in `content`.
    /// `> 1` exactly when `truncated`.
    pub first_line_no: usize,
    pub total_lines: usize,
    pub truncated: bool,
}

/// Read a job's `output.out` for the Monaco viewer, capped to the last
/// [`MAX_VIEWER_LINES`] lines. Streams the file line by line (never loads a
/// hundreds-of-MB file whole — domain rule #5), keeping only the tail window in
/// memory. Empty content (not an error) when there's no dir or output yet.
#[tauri::command]
pub fn read_job_output_for_viewer(
    db: State<'_, DbState>,
    id: String,
) -> Result<OutputContent, AppError> {
    let empty = OutputContent {
        content: String::new(),
        first_line_no: 1,
        total_lines: 0,
        truncated: false,
    };

    let job_dir = {
        let conn = db.lock()?;
        get_job_conn(&conn, &id)?.job_dir
    };
    let Some(job_dir) = job_dir else {
        return Ok(empty);
    };
    let out_path = std::path::Path::new(&job_dir).join("output.out");
    if !out_path.exists() {
        return Ok(empty);
    }

    let reader = BufReader::new(std::fs::File::open(&out_path)?);
    let mut kept: VecDeque<String> = VecDeque::new();
    let mut total_lines = 0usize;
    for line in reader.lines() {
        let line = line?;
        total_lines += 1;
        if kept.len() == MAX_VIEWER_LINES {
            kept.pop_front();
        }
        kept.push_back(line);
    }

    let first_line_no = total_lines.saturating_sub(kept.len()) + 1;
    let truncated = total_lines > kept.len();
    let content = kept.into_iter().collect::<Vec<_>>().join("\n");
    Ok(OutputContent {
        content,
        first_line_no,
        total_lines,
        truncated,
    })
}

/// Max orbital-cube size we hand to the webview. 3Dmol's `VolumeData` parses the WHOLE
/// cube string (an isosurface needs the whole grid — rule #5's stream/tail is impossible
/// here), so the cube IS loaded whole; this cap bounds the worst case. Measured
/// (`orca-plot.md`): 80³ = 6.9 MB, 100³ = 13.5 MB, a 60-atom @120³ ≈ 24 MB — all under
/// 32 MB. A larger request is refused with a "lower the grid" message, not read.
const CUBE_READ_CAP: u64 = 32 * 1024 * 1024;

/// Generate (lazily, cached) and read the `.cube` for one molecular orbital, for the
/// orbital-isosurface viewer (unit 3.15). Returns the cube text, or `None` when the job
/// has no `.gbw` / no `orca_plot` / it produced nothing (xTB/GOAT — a normal state, the
/// section is simply hidden). Errors only on an over-cap cube or an IO failure.
///
/// The cube is a disk artifact in the job dir (`orca_plot.rs`); it is **never** stored in
/// the DB — only its text crosses to the viewer, once, capped.
#[tauri::command]
pub fn read_orbital_cube(
    db: State<'_, DbState>,
    id: String,
    mo_index: u32,
    grid: u32,
) -> Result<Option<String>, AppError> {
    let (job_dir, orca_path) = {
        let conn = db.lock()?;
        let job_dir = get_job_conn(&conn, &id)?.job_dir;
        let orca_path = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'orca_path'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .filter(|p| !p.trim().is_empty());
        (job_dir, orca_path)
    };
    let (Some(job_dir), Some(orca_path)) = (job_dir, orca_path) else {
        return Ok(None);
    };

    let cube_path = crate::orca_plot::ensure_mo_cube(
        &orca_path,
        std::path::Path::new(&job_dir),
        mo_index,
        grid,
    )?;
    let Some(cube_path) = cube_path else {
        return Ok(None);
    };

    let bytes = std::fs::metadata(&cube_path)?.len();
    if bytes > CUBE_READ_CAP {
        return Err(AppError::Internal(format!(
            "orbital cube is {} MB (> {} MB cap) — lower the grid resolution",
            bytes / (1024 * 1024),
            CUBE_READ_CAP / (1024 * 1024),
        )));
    }
    Ok(Some(std::fs::read_to_string(&cube_path)?))
}

/// Backfill the convergence dashboard: replay a job's `output.out` through the
/// incremental parser and return every SCF / optimization datapoint. Returns an
/// empty vec — not an error — when the job has no directory or output yet.
/// Streams the file line by line (never loads it whole — domain rule #5).
#[tauri::command]
pub fn read_job_convergence(
    db: State<'_, DbState>,
    id: String,
) -> Result<Vec<crate::convergence::ConvergenceEvent>, AppError> {
    let job_dir = {
        let conn = db.lock()?;
        get_job_conn(&conn, &id)?.job_dir
    };
    let Some(job_dir) = job_dir else {
        return Ok(Vec::new());
    };
    let out_path = std::path::Path::new(&job_dir).join("output.out");
    if !out_path.exists() {
        return Ok(Vec::new());
    }
    Ok(crate::local_backend::read_convergence(&out_path)?)
}

/// Open a job's directory in the OS file manager.
#[tauri::command]
pub fn open_job_folder(db: State<'_, DbState>, id: String) -> Result<(), AppError> {
    let job_dir = {
        let conn = db.lock()?;
        get_job_conn(&conn, &id)?.job_dir
    };
    let job_dir = job_dir.ok_or_else(|| AppError::Backend("job has no directory yet".into()))?;
    open_in_file_manager(&job_dir)
}

/// Spawn the platform file manager on `path` (Linux-first; also handles macOS /
/// Windows). Detached — we don't wait on the viewer.
fn open_in_file_manager(path: &str) -> Result<(), AppError> {
    #[cfg(target_os = "linux")]
    let program = "xdg-open";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(target_os = "windows")]
    let program = "explorer";

    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map_err(|e| AppError::Backend(format!("failed to open '{path}': {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

    /// A migrated (v2) database in a throwaway temp dir. A process-wide atomic
    /// counter keeps each test's directory unique even under parallel runs.
    fn test_db() -> (Connection, std::path::PathBuf) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "orcastudio-jobs-test-{}-{}",
            std::process::id(),
            n
        ));
        std::fs::remove_dir_all(&dir).ok();
        let conn = init_db(&dir).expect("init_db should succeed");
        (conn, dir)
    }

    #[test]
    fn create_lists_job_as_draft() {
        let (conn, dir) = test_db();

        let job = create_job_conn(&conn, "water opt", "! r2SCAN-3c Opt", None, None).unwrap();
        assert_eq!(job.status, JobStatus::Draft);
        assert!(job.started_at.is_none());
        assert!(job.completed_at.is_none());

        let all = list_jobs_conn(&conn).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, job.id);
        assert_eq!(all[0].status, JobStatus::Draft);
        // No snapshot passed → NULL, not an empty string.
        assert_eq!(job.scene_json, None);
        // v16: a plain create is ungrouped — group_id round-trips as NULL through COLUMNS.
        assert_eq!(job.group_id, None);
        assert_eq!(all[0].group_id, None);

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- rename_job (unit 3): trim + empty-refusal + NotFound, at the Rust boundary ---

    #[test]
    fn rename_job_updates_title() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "old title", "! r2SCAN-3c Opt", None, None).unwrap();

        let renamed = rename_job_conn(&conn, &job.id, "new title").unwrap();
        assert_eq!(renamed.title, "new title");
        // Persisted — a fresh read agrees.
        assert_eq!(get_job_conn(&conn, &job.id).unwrap().title, "new title");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rename_job_trims_whitespace() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "x", "! r2SCAN-3c Opt", None, None).unwrap();

        let renamed = rename_job_conn(&conn, &job.id, "  foo  ").unwrap();
        // The STORED value is trimmed — not "  foo  ".
        assert_eq!(renamed.title, "foo");
        assert_eq!(get_job_conn(&conn, &job.id).unwrap().title, "foo");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// BITE: an empty or whitespace-only title is REFUSED and the stored title is UNCHANGED —
    /// a naive `UPDATE … SET title = ?` would store `""` and go green here.
    #[test]
    fn rename_job_refuses_empty() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "keep me", "! r2SCAN-3c Opt", None, None).unwrap();

        for bad in ["", "   ", "\t\n "] {
            let err = rename_job_conn(&conn, &job.id, bad).unwrap_err();
            assert!(matches!(err, AppError::Backend(_)), "empty title must be refused, got {err:?}");
            // The title is untouched by a refused rename.
            assert_eq!(get_job_conn(&conn, &job.id).unwrap().title, "keep me");
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rename_job_missing_is_not_found() {
        let (conn, dir) = test_db();
        // NotFound-first: even with an empty title, a gone id is NotFound (not the empty-refusal).
        assert!(matches!(
            rename_job_conn(&conn, "no-such-job", "whatever"),
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            rename_job_conn(&conn, "no-such-job", "   "),
            Err(AppError::NotFound(_))
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn create_optts_child_is_draft_generic_source_and_joins_source_pathway() {
        let (conn, dir) = test_db();

        // A GENERIC source job — a relaxed scan today (LooseOpt + a %geom Scan block); the engine
        // does not care what produced it (source-agnostic, ADR-020).
        let scan_input = "! r2SCAN-3c LooseOpt SMD(DMF) TightSCF\n\
             %geom Scan B 0 1 = 3.0, 1.8, 12 end end\n* xyz 0 1\nN 0 0 0\nC 0 0 1.8\n*\n";
        let source = create_job_conn(&conn, "Menshutkin scan", scan_input, None, None).unwrap();

        // The OptTS child input the TS engine (`buildOptTSInput`) would have produced — no Scan,
        // no LooseOpt (the create boundary trusts the pure builder's post-conditions).
        let ts_input = "! r2SCAN-3c SMD(DMF) OptTS Freq TightSCF\n\
             %geom Calc_Hess true end\n* xyz 0 1\nN 0 0 0\nC 0 0 2.353\n*\n";

        // Source NOT on a pathway → the child is a plain draft, pathway_id NULL (the caller
        // submits it to reach `queued`). (Its source stamp is `lineage_writer_tests`' subject.)
        let child = create_optts_job_conn(&conn, "OptTS — Menshutkin", ts_input, &source.id, &SourceFrame::Final {}).unwrap();
        assert_eq!(child.status, JobStatus::Draft);
        assert_eq!(child.pathway_id, None);

        // Put the SOURCE on a pathway and refine again → the refined TS joins that SAME pathway
        // (the reaction view groups guess + TS together), via the shared attach mechanism.
        conn.execute(
            "INSERT INTO reactions (id, name, description) VALUES ('rx1', 'Menshutkin', NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pathways (id, reaction_id, label) VALUES ('pw1', 'rx1', 'sn2')",
            [],
        )
        .unwrap();
        conn.execute("UPDATE jobs SET pathway_id = 'pw1' WHERE id = ?1", params![source.id])
            .unwrap();

        let ts2 = create_optts_job_conn(&conn, "OptTS #2", ts_input, &source.id, &SourceFrame::Final {}).unwrap();
        assert_eq!(
            ts2.pathway_id.as_deref(),
            Some("pw1"),
            "the refined TS joins the source's pathway"
        );

        // Generic-source referential integrity: a missing source is a clean NotFound, and creates
        // NOTHING (no dangling child).
        let before = list_jobs_conn(&conn).unwrap().len();
        let err = create_optts_job_conn(&conn, "orphan", ts_input, "no-such-job", &SourceFrame::Final {}).unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
        assert_eq!(
            list_jobs_conn(&conn).unwrap().len(),
            before,
            "a NotFound source created nothing"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn create_neb_child_stores_product_aux_and_joins_reactant_pathway() {
        let (conn, dir) = test_db();

        // A reactant + product pair (two parsed Opt jobs — the E2 connectivity endpoints).
        let reactant = create_job_conn(&conn, "reactant", "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 0\n*\n", None, None).unwrap();
        let product = create_job_conn(&conn, "product", "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 1.5\n*\n", None, None).unwrap();

        let inp = "! r2SCAN-3c NEB-TS SMD(DMF) TightSCF\n%neb\n  NEB_End_XYZFile \"product.xyz\"\n  NImages 8\nend\n* xyz 0 1\nN 0 0 0\n*\n";
        let product_xyz = "1\nproduct\nN 0 0 1.5\n";
        let child = create_neb_job_conn(&conn, "NEB — Menshutkin", inp, product_xyz, &reactant.id, &product.id).unwrap();
        assert_eq!(child.status, JobStatus::Draft);
        assert_eq!(child.pathway_id, None);

        // The product end image is stored as an aux file (materialized at run, rule #3).
        let aux: String = conn
            .query_row("SELECT aux_files_json FROM jobs WHERE id = ?1", params![child.id], |r| r.get(0))
            .unwrap();
        let map: std::collections::BTreeMap<String, String> = serde_json::from_str(&aux).unwrap();
        assert_eq!(map.get("product.xyz").map(String::as_str), Some(product_xyz));

        // Put the REACTANT on a pathway → the NEB child joins that SAME pathway.
        conn.execute("INSERT INTO reactions (id, name, description) VALUES ('rx1','Menshutkin',NULL)", []).unwrap();
        conn.execute("INSERT INTO pathways (id, reaction_id, label) VALUES ('pw1','rx1','sn2')", []).unwrap();
        conn.execute("UPDATE jobs SET pathway_id = 'pw1' WHERE id = ?1", params![reactant.id]).unwrap();
        let child2 = create_neb_job_conn(&conn, "NEB #2", inp, product_xyz, &reactant.id, &product.id).unwrap();
        assert_eq!(child2.pathway_id.as_deref(), Some("pw1"), "the NEB child joins the reactant's pathway");

        // Referential integrity: a missing endpoint is a clean NotFound, creating nothing.
        let before = list_jobs_conn(&conn).unwrap().len();
        let err = create_neb_job_conn(&conn, "orphan", inp, product_xyz, &reactant.id, "no-such-job").unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
        assert_eq!(list_jobs_conn(&conn).unwrap().len(), before, "a NotFound endpoint created nothing");

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Group inheritance: a result-derived child DEFAULTS into the source's group ---
    // (ADR-019 group inherit; orthogonal to pathway_id / the source FKs). The New Job path
    // (plain `create_job`) is UNCHANGED — see `create_lists_job_as_draft` (group_id NULL).

    /// Insert a root group and put `job_id` in it (mirrors the group data layer inline, without
    /// importing `commands::groups`).
    fn put_in_group(conn: &Connection, group_id: &str, name: &str, job_id: &str) {
        conn.execute(
            "INSERT INTO groups (id, name, parent_id) VALUES (?1, ?2, NULL)",
            params![group_id, name],
        )
        .unwrap();
        conn.execute(
            "UPDATE jobs SET group_id = ?1 WHERE id = ?2",
            params![group_id, job_id],
        )
        .unwrap();
    }

    #[test]
    fn optts_child_inherits_source_group() {
        let (conn, dir) = test_db();
        let source =
            create_job_conn(&conn, "scan", "! r2SCAN-3c LooseOpt\n* xyz 0 1\nN 0 0 0\n*\n", None, None)
                .unwrap();
        put_in_group(&conn, "g1", "Menshutkin", &source.id);

        let ts_input = "! r2SCAN-3c OptTS Freq\n%geom Calc_Hess true end\n* xyz 0 1\nN 0 0 0\n*\n";
        let child = create_optts_job_conn(&conn, "OptTS", ts_input, &source.id, &SourceFrame::Final {}).unwrap();
        // BITE: without the inherit, child.group_id is NULL → this goes red.
        assert_eq!(
            child.group_id.as_deref(),
            Some("g1"),
            "OptTS child lands in the source's group"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn neb_child_inherits_reactant_group() {
        let (conn, dir) = test_db();
        let reactant =
            create_job_conn(&conn, "reactant", "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 0\n*\n", None, None)
                .unwrap();
        let product =
            create_job_conn(&conn, "product", "! r2SCAN-3c Opt\n* xyz 0 1\nN 0 0 1.5\n*\n", None, None)
                .unwrap();
        put_in_group(&conn, "g1", "study", &reactant.id);

        let inp = "! r2SCAN-3c NEB-TS\n%neb\n NEB_End_XYZFile \"product.xyz\"\nend\n* xyz 0 1\nN 0 0 0\n*\n";
        let child = create_neb_job_conn(
            &conn,
            "NEB",
            inp,
            "1\np\nN 0 0 1.5\n",
            &reactant.id,
            &product.id,
        )
        .unwrap();
        assert_eq!(
            child.group_id.as_deref(),
            Some("g1"),
            "NEB child lands in the reactant's group"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reopt_child_inherits_ensemble_group() {
        let (conn, dir) = test_db();
        let source =
            create_job_conn(&conn, "GOAT", "! XTB GOAT\n* xyz 0 1\nC 0 0 0\n*\n", None, None).unwrap();
        put_in_group(&conn, "g1", "conformers", &source.id);

        let child = create_reopt_job_conn(
            &conn,
            "re-opt",
            "! r2SCAN-3c Opt Freq\n* xyz 0 1\nC 0 0 0\n*\n",
            &source.id,
            0,
        )
        .unwrap();
        assert_eq!(
            child.group_id.as_deref(),
            Some("g1"),
            "re-opt child lands in the ensemble's group"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// BITE: an ungrouped source → an ungrouped child, and NO group row is fabricated (an impl
    /// that invents a root group goes red on both asserts).
    #[test]
    fn child_of_ungrouped_source_is_ungrouped() {
        let (conn, dir) = test_db();
        let source =
            create_job_conn(&conn, "scan", "! r2SCAN-3c LooseOpt\n* xyz 0 1\nN 0 0 0\n*\n", None, None)
                .unwrap();
        assert_eq!(source.group_id, None);

        let ts_input = "! r2SCAN-3c OptTS Freq\n* xyz 0 1\nN 0 0 0\n*\n";
        let child = create_optts_job_conn(&conn, "OptTS", ts_input, &source.id, &SourceFrame::Final {}).unwrap();
        assert_eq!(
            child.group_id, None,
            "ungrouped source → ungrouped child (no invented group)"
        );
        let groups: i64 = conn
            .query_row("SELECT COUNT(*) FROM groups", [], |r| r.get(0))
            .unwrap();
        assert_eq!(groups, 0, "no group row invented for an ungrouped source");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// ORTHOGONALITY BITE: a source with BOTH a pathway and a group → the child inherits BOTH,
    /// independently (ADR-019 Decision 5 — group_id is orthogonal to pathway_id).
    #[test]
    fn inherit_does_not_disturb_pathway_attach() {
        let (conn, dir) = test_db();
        let source =
            create_job_conn(&conn, "scan", "! r2SCAN-3c LooseOpt\n* xyz 0 1\nN 0 0 0\n*\n", None, None)
                .unwrap();
        put_in_group(&conn, "g1", "Menshutkin", &source.id);
        conn.execute(
            "INSERT INTO reactions (id, name, description) VALUES ('rx1','Menshutkin',NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pathways (id, reaction_id, label) VALUES ('pw1','rx1','sn2')",
            [],
        )
        .unwrap();
        conn.execute("UPDATE jobs SET pathway_id = 'pw1' WHERE id = ?1", params![source.id])
            .unwrap();

        let ts_input = "! r2SCAN-3c OptTS Freq\n* xyz 0 1\nN 0 0 0\n*\n";
        let child = create_optts_job_conn(&conn, "OptTS", ts_input, &source.id, &SourceFrame::Final {}).unwrap();
        assert_eq!(child.pathway_id.as_deref(), Some("pw1"), "pathway attach preserved");
        assert_eq!(child.group_id.as_deref(), Some("g1"), "group inherited independently");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// ADR-024 o29 item 8: the detail's retry links name each partner (id and title) only while it
    /// exists — a deleted original or retry is `None`, never its stale id — and an unknown job is
    /// `NotFound`. NEGATIVE CONTROL (`ctl:links_gone`): read `retry_of` from the stored id without the
    /// existence probe → the deleted original is still linked → red.
    #[test]
    fn retry_links_name_each_partner_while_it_exists() {
        let (conn, dir) = test_db();
        let lost = create_job_conn(&conn, "water", "! SP", None, None).unwrap();
        let retry = create_job_conn(&conn, "water (retry)", "! SP", None, None).unwrap();
        conn.execute("UPDATE jobs SET status = 'lost' WHERE id = ?1", params![lost.id]).unwrap();
        conn.execute("UPDATE jobs SET retry_of_job_id = ?1, auto_retry = 1 WHERE id = ?2", params![lost.id, retry.id]).unwrap();
        let p = |j: &Job| Some(RetryPartner { id: j.id.clone(), title: j.title.clone() });
        assert_eq!(retry_links_conn(&conn, &lost.id).unwrap(), RetryLinks { retry_of: None, retried_as: p(&retry) });
        assert_eq!(retry_links_conn(&conn, &retry.id).unwrap(), RetryLinks { retry_of: p(&lost), retried_as: None });
        delete_job_conn(&conn, &lost.id).unwrap();
        assert_eq!(
            retry_links_conn(&conn, &retry.id).unwrap(),
            RetryLinks { retry_of: None, retried_as: None },
            "[ctl:links_gone] a deleted original is not linked"
        );
        assert!(matches!(retry_links_conn(&conn, "nope"), Err(AppError::NotFound(_))));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// ADR-024 o29 Fork B: a `lost` re-opt child that was retried automatically is superseded by its
    /// retry (which copies the ensemble linkage), so the aggregate holds one row per conformer and the
    /// retry stands for it; delete the retry and the lost child reappears (as failed, which is
    /// correct). A `lost` child with no retry stays. NEGATIVE CONTROL (`ctl:reopt_superseded`): drop the
    /// `AND NOT (j.status = 'lost' AND EXISTS …)` filter → conformer 1 counted twice → red.
    #[test]
    fn a_retried_lost_reopt_child_is_superseded_by_its_retry() {
        let (conn, dir) = test_db();
        let xyz = "! XTB GOAT\n* xyz 0 1\nC 0 0 0\nC 1 0 0\nH 2 0 0\n*\n";
        let child_input = "! r2SCAN-3c Opt Freq\n* xyz 0 1\nC 0 0 0\nC 1 0 0\nH 2 0 0\n*\n";
        let source = create_job_conn(&conn, "goat", xyz, None, None).unwrap();
        let child0 = create_reopt_job_conn(&conn, "re-opt #0", child_input, &source.id, 0).unwrap();
        let child1 = create_reopt_job_conn(&conn, "re-opt #1", child_input, &source.id, 1).unwrap();
        let child2 = create_reopt_job_conn(&conn, "re-opt #2", child_input, &source.id, 2).unwrap();
        conn.execute("UPDATE jobs SET status = 'lost' WHERE id IN (?1, ?2)", params![child1.id, child2.id]).unwrap();
        let retry = create_reopt_job_conn(&conn, "re-opt #1 (retry)", child_input, &source.id, 1).unwrap();
        conn.execute("UPDATE jobs SET retry_of_job_id = ?1, auto_retry = 1, status = 'queued' WHERE id = ?2", params![child1.id, retry.id])
            .unwrap();

        let rows = |conn: &Connection| -> Vec<(i64, String, String)> {
            read_conformer_reoptimization_conn(conn, &source.id)
                .unwrap()
                .children
                .into_iter()
                .map(|c| (c.source_conformer_index, c.job_id, c.status))
                .collect()
        };
        assert_eq!(
            rows(&conn),
            vec![
                (0, child0.id.clone(), "draft".to_string()),
                (1, retry.id.clone(), "queued".to_string()),
                (2, child2.id.clone(), "lost".to_string()),
            ],
            "[ctl:reopt_superseded] one row per conformer: the retry stands for conformer 1, an unretried lost child stays"
        );
        let agg = read_conformer_reoptimization_conn(&conn, &source.id).unwrap();
        assert_eq!(agg.freq_requested_count, 3, "every count sees one row per conformer");

        // The retry ends (a terminal job can be deleted) and the user deletes it.
        conn.execute("UPDATE jobs SET status = 'failed' WHERE id = ?1", params![retry.id]).unwrap();
        delete_job_conn(&conn, &retry.id).unwrap();
        assert_eq!(
            rows(&conn).into_iter().map(|(i, id, status)| (i, id == child1.id, status)).collect::<Vec<_>>()[1],
            (1, true, "lost".to_string()),
            "a deleted retry makes the lost child reappear"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_reopt_groups_by_source_and_reads_energies() {
        let (conn, dir) = test_db();

        // Source GOAT job (butane: 4 C then 10 H).
        let source_xyz = "! XTB GOAT\n* xyz 0 1\nC 0 0 0\nC 1 0 0\nH 2 0 0\n*\n";
        let source = create_job_conn(&conn, "Conformer search — butane", source_xyz, None, None)
            .unwrap();
        // A DIFFERENT GOAT job whose children must NOT bleed into the aggregate.
        let other = create_job_conn(&conn, "other search", source_xyz, None, None).unwrap();

        // Child 0 — Opt+Freq, completed with G + 0 imaginary (a clean minimum).
        let child0 = create_reopt_job_conn(
            &conn,
            "re-opt #0",
            "! r2SCAN-3c Opt Freq\n* xyz 0 1\nC 0 0 0\nC 1 0 0\nH 2 0 0\n*\n",
            &source.id,
            0,
        )
        .unwrap();
        // Child 1 — Opt+Freq, completed but Freq FAILED (no G), 1 imaginary (a saddle).
        let child1 = create_reopt_job_conn(
            &conn,
            "re-opt #1",
            "! r2SCAN-3c Opt Freq\n* xyz 0 1\nC 0 0 0\nC 1 0 0\nH 2 0 0\n*\n",
            &source.id,
            1,
        )
        .unwrap();
        // Child 2 — still running: no results row at all.
        let _child2 = create_reopt_job_conn(
            &conn,
            "re-opt #2",
            "! r2SCAN-3c Opt Freq\n* xyz 0 1\nC 0 0 0\nC 1 0 0\nH 2 0 0\n*\n",
            &source.id,
            2,
        )
        .unwrap();
        // Child of the OTHER job — must be excluded by grouping.
        create_reopt_job_conn(&conn, "other child", "! r2SCAN-3c Opt Freq", &other.id, 0)
            .unwrap();

        // Parsed results: child0 has electronic + G; child1 has electronic only + imaginary.
        conn.execute(
            "INSERT INTO results (job_id, final_energy_eh, free_energy_g_eh, imaginary_count, data_json, parser_version) \
             VALUES (?1, -157.5, -157.4, 0, '{}', 4)",
            params![child0.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO results (job_id, final_energy_eh, free_energy_g_eh, imaginary_count, data_json, parser_version) \
             VALUES (?1, -157.49, NULL, 1, '{}', 4)",
            params![child1.id],
        )
        .unwrap();

        let agg = read_conformer_reoptimization_conn(&conn, &source.id).unwrap();

        // Grouping: exactly the 3 children of `source`, ordered by conformer index.
        assert_eq!(agg.children.len(), 3);
        assert_eq!(
            agg.children.iter().map(|c| c.source_conformer_index).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );

        // Child 0 — electronic + G present, 0 imaginary, Freq requested.
        assert_eq!(agg.children[0].electronic_energy_eh, Some(-157.5));
        assert_eq!(agg.children[0].gibbs_eh, Some(-157.4));
        assert_eq!(agg.children[0].imaginary_count, Some(0));
        assert!(agg.children[0].freq_requested);
        assert_eq!(agg.children[0].method.as_deref(), Some("r2SCAN-3c"));
        assert!(!agg.children[0].element_mismatch);

        // Child 1 — electronic present, G ABSENT (Freq failed), 1 imaginary (saddle).
        assert_eq!(agg.children[1].electronic_energy_eh, Some(-157.49));
        assert_eq!(agg.children[1].gibbs_eh, None);
        assert_eq!(agg.children[1].imaginary_count, Some(1));

        // Child 2 — no results row → all energies None, but still LISTED (never dropped).
        assert_eq!(agg.children[2].electronic_energy_eh, None);
        assert_eq!(agg.children[2].gibbs_eh, None);
        assert_eq!(agg.children[2].imaginary_count, None);

        // All 3 requested Freq → ΔG-mode, consistent.
        assert_eq!(agg.freq_requested_count, 3);
        assert!(!agg.mode_inconsistent);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_reopt_flags_element_mismatch_and_mode_inconsistency() {
        let (conn, dir) = test_db();
        let source = create_job_conn(
            &conn,
            "src",
            "! XTB GOAT\n* xyz 0 1\nC 0 0 0\nC 1 0 0\nH 2 0 0\n*\n",
            None,
            None,
        )
        .unwrap();

        // A child with a DIFFERENT composition (N instead of C) — must be flagged.
        create_reopt_job_conn(
            &conn,
            "wrong-atoms",
            "! r2SCAN-3c Opt Freq\n* xyz 0 1\nN 0 0 0\nC 1 0 0\nH 2 0 0\n*\n",
            &source.id,
            0,
        )
        .unwrap();
        // An Opt-ONLY child (no Freq) alongside a Freq child → mixed mode.
        create_reopt_job_conn(
            &conn,
            "opt-only",
            "! r2SCAN-3c Opt\n* xyz 0 1\nC 0 0 0\nC 1 0 0\nH 2 0 0\n*\n",
            &source.id,
            1,
        )
        .unwrap();

        let agg = read_conformer_reoptimization_conn(&conn, &source.id).unwrap();
        assert!(agg.children[0].element_mismatch, "N≠C composition must be flagged");
        assert!(!agg.children[1].element_mismatch);
        assert!(agg.children[0].freq_requested);
        assert!(!agg.children[1].freq_requested);
        assert!(agg.mode_inconsistent, "one Freq + one Opt-only is a mixed set");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn create_reopt_job_tags_source_and_conformer() {
        let (conn, dir) = test_db();

        // A source GOAT ensemble job, then a re-opt child of its conformer #2.
        let source = create_job_conn(&conn, "Conformer search — butane", "! XTB GOAT", None, None)
            .unwrap();
        let child = create_reopt_job_conn(
            &conn,
            "re-opt #2 — Conformer search — butane",
            "! r2SCAN-3c Opt Freq\n* xyz 0 1\nC 0 0 0\n*\n",
            &source.id,
            2,
        )
        .unwrap();

        // The child is a fresh draft (the caller submits it into the queue).
        assert_eq!(child.status, JobStatus::Draft);
        assert_ne!(child.id, source.id);

        // The two linkage FKs are stored (read them directly — they're not on the
        // Job model yet, that's D2b's read side).
        let (src_job, src_idx): (Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT source_ensemble_job_id, source_conformer_index FROM jobs WHERE id = ?1",
                params![child.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(src_job.as_deref(), Some(source.id.as_str()));
        assert_eq!(src_idx, Some(2));

        // The source job is untouched — no back-link, still a standalone job.
        let (src_src, _): (Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT source_ensemble_job_id, source_conformer_index FROM jobs WHERE id = ?1",
                params![source.id],
                |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?)),
            )
            .unwrap();
        assert_eq!(src_src, None, "the source ensemble job is not itself a re-opt child");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn create_persists_and_reloads_scene_json() {
        let (conn, dir) = test_db();

        let snap = r#"{"version":1,"fragments":[],"multiplicity":1}"#;
        let job = create_job_conn(&conn, "with scene", "! HF", Some(snap), None).unwrap();
        assert_eq!(job.scene_json.as_deref(), Some(snap));

        // Survives a fresh hydration (get + list both read the new column).
        let reloaded = get_job_conn(&conn, &job.id).unwrap();
        assert_eq!(reloaded.scene_json.as_deref(), Some(snap));
        let listed = list_jobs_conn(&conn).unwrap();
        assert_eq!(listed[0].scene_json.as_deref(), Some(snap));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn create_persists_and_reloads_scene_log_json() {
        // Unit 2b: the operation log column (v11) is co-written with scene_json and
        // reads back on get + list. The store owns the log format; this only checks
        // the column round-trips the opaque string.
        let (conn, dir) = test_db();

        let snap = r#"{"version":2,"fragments":[],"multiplicity":1,"nextAtomId":0}"#;
        let log = r#"{"version":1,"pointer":-1,"entries":[]}"#;
        let job = create_job_conn(&conn, "with log", "! HF", Some(snap), Some(log)).unwrap();
        assert_eq!(job.scene_log_json.as_deref(), Some(log));

        let reloaded = get_job_conn(&conn, &job.id).unwrap();
        assert_eq!(reloaded.scene_log_json.as_deref(), Some(log));
        let listed = list_jobs_conn(&conn).unwrap();
        assert_eq!(listed[0].scene_log_json.as_deref(), Some(log));

        // A job with no log → NULL (not empty string) — the legacy restore branch.
        let bare = create_job_conn(&conn, "no log", "! HF", None, None).unwrap();
        assert_eq!(bare.scene_log_json, None);

        std::fs::remove_dir_all(&dir).ok();
    }

    // A v2 scene (HF) and an input whose coordinate block matches it in order.
    const HF_SCENE: &str = r#"{"version":2,"fragments":[{"id":"a","name":"HF","atoms":[
        {"id":0,"element":"F","x":0.0,"y":0.0,"z":0.0},
        {"id":1,"element":"H","x":0.0,"y":0.0,"z":0.92}
    ],"charge":0,"source":"editor"}],"multiplicity":1,"nextAtomId":2}"#;

    fn stored_index_map(conn: &Connection, id: &str) -> crate::results::StoredIndexMap {
        let raw: String = conn
            .query_row("SELECT index_map_json FROM jobs WHERE id = ?1", [id], |r| r.get(0))
            .unwrap();
        serde_json::from_str(&raw).unwrap()
    }

    #[test]
    fn create_mints_the_index_map_from_matching_text() {
        let (conn, dir) = test_db();
        let input = "! HF def2-SVP\n* xyz 0 1\nF 0.0 0.0 0.0\nH 0.0 0.0 0.92\n*\n";
        let job = create_job_conn(&conn, "hf", input, Some(HF_SCENE), None).unwrap();
        assert_eq!(
            stored_index_map(&conn, &job.id),
            crate::results::StoredIndexMap::Minted(vec![0, 1])
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn create_skips_the_map_when_text_reorders_the_scene() {
        // Negative control (a): the submitted text swaps F and H vs the scene → a
        // self-describing SKIP, NOT a silent identity mint (which would mislabel
        // per-atom data). The job is still created (input validity is ORCA's business).
        let (conn, dir) = test_db();
        let input = "! HF\n* xyz 0 1\nH 0.0 0.0 0.92\nF 0.0 0.0 0.0\n*\n"; // reordered
        let job = create_job_conn(&conn, "hf", input, Some(HF_SCENE), None).unwrap();
        assert_eq!(job.status, JobStatus::Draft); // not blocked
        match stored_index_map(&conn, &job.id) {
            crate::results::StoredIndexMap::Skipped(reason) => {
                assert!(reason.contains("element"), "reason: {reason}");
            }
            other => panic!("expected a self-describing skip, got {other:?}"),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn create_without_a_scene_skips_the_map() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "raw", "! HF\n* xyz 0 1\nF 0 0 0\nH 0 0 1\n*\n", None, None).unwrap();
        assert!(matches!(
            stored_index_map(&conn, &job.id),
            crate::results::StoredIndexMap::Skipped(_)
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn running_sets_started_at() {
        let (conn, dir) = test_db();

        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        update_job_status_conn(&conn, &job.id, "running").unwrap();

        let reloaded = get_job_conn(&conn, &job.id).unwrap();
        assert_eq!(reloaded.status, JobStatus::Running);
        assert!(reloaded.started_at.is_some());
        assert!(reloaded.completed_at.is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn completed_sets_completed_at() {
        let (conn, dir) = test_db();

        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        update_job_status_conn(&conn, &job.id, "completed").unwrap();

        let reloaded = get_job_conn(&conn, &job.id).unwrap();
        assert_eq!(reloaded.status, JobStatus::Completed);
        assert!(reloaded.completed_at.is_some());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_missing_job_is_not_found() {
        let (conn, dir) = test_db();

        let err = get_job_conn(&conn, "no-such-id").unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn update_missing_job_is_not_found() {
        let (conn, dir) = test_db();

        let err = update_job_status_conn(&conn, "no-such-id", "running").unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn set_job_dir_persists() {
        let (conn, dir) = test_db();

        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        set_job_dir_conn(&conn, &job.id, "/data/jobs/abc").unwrap();

        let reloaded = get_job_conn(&conn, &job.id).unwrap();
        assert_eq!(reloaded.job_dir.as_deref(), Some("/data/jobs/abc"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn finalize_sets_status_error_and_timestamp() {
        let (conn, dir) = test_db();

        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        finalize_job_conn(&conn, &job.id, JobStatus::Failed, Some("boom")).unwrap();

        let reloaded = get_job_conn(&conn, &job.id).unwrap();
        assert_eq!(reloaded.status, JobStatus::Failed);
        assert_eq!(reloaded.error_message.as_deref(), Some("boom"));
        assert!(reloaded.completed_at.is_some());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// ADR-024 o25.1, o25.11 (Status): `lost` is terminal — `update_job_status_conn` stamps
    /// `completed_at` for it like the other terminal states, and a lost row can be deleted like any
    /// terminal one. NEGATIVE CONTROL (`run_54b_controls.sh status-lost-no-stamp`): the `Lost` arm
    /// moved to the non-stamping arm → red.
    #[test]
    fn a_lost_status_stamps_completed_at_and_the_row_can_be_deleted() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        update_job_status_conn(&conn, &job.id, "lost").unwrap();
        let reloaded = get_job_conn(&conn, &job.id).unwrap();
        assert_eq!(reloaded.status, JobStatus::Lost);
        assert!(reloaded.completed_at.is_some(), "a terminal state stamps completed_at");
        assert!(delete_job_conn(&conn, &job.id).is_ok(), "a lost row is deletable like any terminal one");
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- delete_job_conn (Phase 4.7.1): DB core + FK cleanup + terminal-states guard ---

    /// Insert a minimal reaction row (id, name) — grouping metadata for the
    /// reference-row test.
    fn insert_reaction(conn: &Connection, id: &str, name: &str) {
        conn.execute(
            "INSERT INTO reactions (id, name) VALUES (?1, ?2)",
            params![id, name],
        )
        .unwrap();
    }

    /// Insert a minimal parsed `results` row for `job_id` (proves ON DELETE CASCADE).
    fn insert_results(conn: &Connection, job_id: &str) {
        conn.execute(
            "INSERT INTO results (job_id, final_energy_eh, data_json, parser_version) \
             VALUES (?1, -76.4, '{}', 4)",
            params![job_id],
        )
        .unwrap();
    }

    #[test]
    fn delete_job_removes_it_and_cascades_results() {
        let (conn, dir) = test_db();

        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        insert_results(&conn, &job.id);

        let returned_dir = delete_job_conn(&conn, &job.id).unwrap();
        assert!(returned_dir.is_none(), "no job_dir was set → None");

        // Job gone.
        assert!(matches!(
            get_job_conn(&conn, &job.id),
            Err(AppError::NotFound(_))
        ));
        // Results row removed AUTOMATICALLY by ON DELETE CASCADE (never by hand).
        let results_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM results WHERE job_id = ?1",
                params![job.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(results_count, 0, "results cascade should have fired");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// ADR-024 o15.2: `delete_job` claims the in-flight guard — a busy job (a poller step, a remote
    /// command) is refused and keeps its row; a free one is deleted and its live state and poller
    /// memory are dropped. NEGATIVE CONTROL: drop the `acquire` from `delete_job_guarded` → red.
    #[test]
    fn delete_job_refuses_a_busy_job_and_drops_its_poller_state() {
        use crate::poller::live_log::LiveLog;
        use crate::poller::plan::PollerMemory;
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        let db = DbState(std::sync::Mutex::new(conn));
        let (in_flight, live, memory) = (InFlight::default(), LiveLog::new(), PollerMemory::new());
        let sink = crate::poller::RecordingSink::default();
        live.open(&job.id, &sink);
        live.begin(&job.id);
        memory.set_fetching(&job.id);

        let held = in_flight.acquire(&job.id).unwrap();
        let refused = delete_job_guarded(&in_flight, &db, &live, &memory, &job.id);
        assert!(matches!(&refused, Err(AppError::Conflict(m)) if m.contains("already in progress")), "{refused:?}");
        assert!(get_job_conn(&db.lock().unwrap(), &job.id).is_ok(), "the busy job's row is kept");
        drop(held);

        delete_job_guarded(&in_flight, &db, &live, &memory, &job.id).unwrap();
        assert!(matches!(get_job_conn(&db.lock().unwrap(), &job.id), Err(AppError::NotFound(_))));
        assert!(!live.has_state(&job.id) && !memory.get(&job.id).fetching, "its poller state is dropped");
        assert!(!in_flight.is_busy(&job.id), "the guard is released");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_job_returns_its_job_dir() {
        let (conn, dir) = test_db();

        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        set_job_dir_conn(&conn, &job.id, "/data/jobs/xyz").unwrap();

        let returned_dir = delete_job_conn(&conn, &job.id).unwrap();
        assert_eq!(returned_dir.as_deref(), Some("/data/jobs/xyz"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_job_nulls_reopt_children() {
        let (conn, dir) = test_db();

        let source = create_job_conn(&conn, "GOAT source", "! XTB GOAT", None, None).unwrap();
        let child = create_reopt_job_conn(&conn, "re-opt #0", "! r2SCAN-3c Opt", &source.id, 3)
            .unwrap();

        delete_job_conn(&conn, &source.id).unwrap();

        // Child survives as a standalone job with BOTH linkage FKs nulled.
        let reloaded = get_job_conn(&conn, &child.id).unwrap();
        assert_eq!(reloaded.id, child.id, "child still present");
        let (src, idx): (Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT source_ensemble_job_id, source_conformer_index FROM jobs WHERE id = ?1",
                params![child.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(src, None, "source_ensemble_job_id nulled");
        assert_eq!(idx, None, "source_conformer_index nulled");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_job_drops_reference_rows() {
        let (conn, dir) = test_db();

        insert_reaction(&conn, "rxn1", "reduction");
        let job = create_job_conn(&conn, "reference job", "! HF", None, None).unwrap();
        conn.execute(
            "INSERT INTO reaction_reference_jobs (reaction_id, job_id) VALUES (?1, ?2)",
            params!["rxn1", job.id],
        )
        .unwrap();

        delete_job_conn(&conn, &job.id).unwrap();

        // The reference row is gone; the reaction row survives (jobs-survive, reaction side).
        let ref_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reaction_reference_jobs WHERE job_id = ?1",
                params![job.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ref_count, 0, "reference row dropped");
        let rxn_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reactions WHERE id = 'rxn1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rxn_count, 1, "the reaction itself survives");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_job_absent_is_not_found() {
        let (conn, dir) = test_db();
        assert!(matches!(
            delete_job_conn(&conn, "no-such-job"),
            Err(AppError::NotFound(_))
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_job_refuses_running() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        update_job_status_conn(&conn, &job.id, JobStatus::Running.as_str()).unwrap();

        assert!(matches!(
            delete_job_conn(&conn, &job.id),
            Err(AppError::Backend(_))
        ));
        // Still present — nothing was deleted.
        assert!(get_job_conn(&conn, &job.id).is_ok());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_job_refuses_queued() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        update_job_status_conn(&conn, &job.id, JobStatus::Queued.as_str()).unwrap();

        assert!(matches!(
            delete_job_conn(&conn, &job.id),
            Err(AppError::Backend(_))
        ));
        assert!(get_job_conn(&conn, &job.id).is_ok());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A live remote job is refused with the remote reason (ADR-024 o item 2); a finished one is
    /// deleted like any other (its server dir stays: nothing is deleted on the server in 5.3).
    /// `cancelling` too (o22.5): the local guard below `refuse_if_remote_live` names only the local
    /// live states, so this is the one predicate keeping a cancelling job. NEGATIVE CONTROL: drop
    /// `Cancelling` from `refuse_if_remote_live` and the delete goes through → red.
    #[test]
    fn delete_job_refuses_a_cancelling_remote_job() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        conn.execute(
            "UPDATE jobs SET status = 'cancelling', remote_host = 'uni', remote_job_dir = '/r/jobs/' || id, \
             remote_socket = '/r/tsp/slot0.sock' WHERE id = ?1",
            params![job.id],
        )
        .unwrap();
        let err = delete_job_conn(&conn, &job.id).unwrap_err();
        assert!(err.to_string().contains("is cancelling on server uni"), "{err}");
        assert!(get_job_conn(&conn, &job.id).is_ok(), "the row survives");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_job_refuses_a_live_remote_job_with_the_remote_reason() {
        let (conn, dir) = test_db();
        let job = create_job_conn(&conn, "j", "! HF", None, None).unwrap();
        conn.execute(
            "UPDATE jobs SET status = 'queued', remote_host = 'uni', remote_job_dir = '/r/jobs/' || id, \
             remote_socket = '/r/tsp/slot0.sock' WHERE id = ?1",
            params![job.id],
        )
        .unwrap();
        let err = delete_job_conn(&conn, &job.id).unwrap_err();
        assert!(err.to_string().contains("is queued on server uni: cancel it first (the cancel goes through the server)"), "{err}");
        assert!(get_job_conn(&conn, &job.id).is_ok());
        update_job_status_conn(&conn, &job.id, "failed").unwrap();
        delete_job_conn(&conn, &job.id).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- the delete backstop (ADR-027 M4 amendment, item 6; decided by Anton, 2026-11-23) ---------

    /// A charged MCP draft in step B (`mcp_state = 'submitting'`) on a fresh migrated database,
    /// with a reaction reference row on it (so a refusal that touched anything before refusing
    /// would show). Returns the database, the job id and its grant id.
    fn submitting_job(tag: &str) -> (crate::mcp::test_db::TestDb, String, String) {
        let db = crate::mcp::test_db::TestDb::new(tag);
        let g = crate::mcp::test_db::grant(&db.conn, 3, 2);
        db.job("sub", "draft", Some(&g.id));
        db.conn.execute("UPDATE jobs SET mcp_state = 'submitting' WHERE id = 'sub'", []).unwrap();
        insert_reaction(&db.conn, "r1", "rxn");
        db.conn
            .execute("INSERT INTO reaction_reference_jobs (reaction_id, job_id) VALUES ('r1', 'sub')", [])
            .unwrap();
        (db, "sub".into(), g.id)
    }

    fn is_claude_submitting(err: &AppError) -> bool {
        matches!(err, AppError::Conflict(m) if m.contains("Claude is submitting job")
            && m.contains("it can be deleted once Claude's create_job ends, or once MCP is on and reconciles it"))
    }

    /// The one job-delete body (`delete_job_conn`) refuses a job Claude is submitting, touching
    /// nothing, and deletes it once step C has cleared the flag. NEGATIVE CONTROL: drop the
    /// `refuse_delete_while_mcp_submitting` call from `delete_job_conn` → the first assert is red.
    #[test]
    fn delete_job_conn_refuses_a_job_claude_is_submitting() {
        let (db, id, gid) = submitting_job("del-conn");
        let err = delete_job_conn(&db.conn, &id).unwrap_err();
        assert!(is_claude_submitting(&err), "{err:?}");
        assert!(get_job_conn(&db.conn, &id).is_ok(), "the row survives");
        let refs: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM reaction_reference_jobs WHERE job_id = ?1", params![id], |r| r.get(0))
            .unwrap();
        assert_eq!(refs, 1, "nothing was touched before the refusal");
        assert_eq!(db.charged(&gid), 0, "the counter is not the delete's business");

        // Step C cleared the flag (here: the refusal arm's refund), and the job is deletable again.
        db.conn.execute("UPDATE jobs SET mcp_state = NULL, grant_id = NULL WHERE id = ?1", params![id]).unwrap();
        delete_job_conn(&db.conn, &id).unwrap();
        assert!(matches!(get_job_conn(&db.conn, &id), Err(AppError::NotFound(_))));
    }

    /// The `delete_job` command's body — the single delete and each step of the screen's bulk loop —
    /// refuses a submitting job, keeps its poller state, and releases the in-flight guard it
    /// claimed. NEGATIVE CONTROL: the same one as above (the command reaches the row through
    /// `delete_job_conn`) → red.
    #[test]
    fn delete_job_guarded_refuses_a_job_claude_is_submitting_and_keeps_its_state() {
        use crate::poller::live_log::LiveLog;
        use crate::poller::plan::PollerMemory;
        let (db, id, _) = submitting_job("del-guarded");
        let state = DbState(std::sync::Mutex::new(db.open_another()));
        let (in_flight, live, memory) = (InFlight::default(), LiveLog::new(), PollerMemory::new());
        memory.set_fetching(&id);

        let refused = delete_job_guarded(&in_flight, &state, &live, &memory, &id);
        assert!(matches!(&refused, Err(e) if is_claude_submitting(e)), "{refused:?}");
        assert!(get_job_conn(&state.lock().unwrap(), &id).is_ok(), "the row survives");
        assert!(memory.get(&id).fetching, "a refused delete does not drop the poller's memory of the job");
        assert!(!in_flight.is_busy(&id), "the guard is released");

        // The bulk loop is `delete_job` once per id: a submitting row among others fails alone.
        db.job("plain", "failed", None);
        assert!(delete_job_guarded(&in_flight, &state, &live, &memory, &id).is_err());
        delete_job_guarded(&in_flight, &state, &live, &memory, "plain").unwrap();
        assert!(get_job_conn(&state.lock().unwrap(), &id).is_ok());
    }

    /// NEGATIVE CONTROL — proves FK enforcement is ON and the A1 cleanup is
    /// REQUIRED, not decoration. With a re-opt child pointing at a job, a RAW
    /// `DELETE FROM jobs` WITHOUT the pre-delete NULL trips the RESTRICT FK.
    #[test]
    fn raw_delete_without_cleanup_hits_fk_constraint() {
        let (conn, dir) = test_db();

        let source = create_job_conn(&conn, "GOAT source", "! XTB GOAT", None, None).unwrap();
        let _child = create_reopt_job_conn(&conn, "re-opt #0", "! r2SCAN-3c Opt", &source.id, 0)
            .unwrap();

        // No cleanup — the child's source_ensemble_job_id still RESTRICT-references source.
        let raw = conn.execute("DELETE FROM jobs WHERE id = ?1", params![source.id]);
        assert!(
            raw.is_err(),
            "raw delete must fail the FK constraint (enforcement is ON)"
        );
        // And with the reference-row FK too.
        insert_reaction(&conn, "rxn1", "r");
        let refjob = create_job_conn(&conn, "ref", "! HF", None, None).unwrap();
        conn.execute(
            "INSERT INTO reaction_reference_jobs (reaction_id, job_id) VALUES (?1, ?2)",
            params!["rxn1", refjob.id],
        )
        .unwrap();
        let raw2 = conn.execute("DELETE FROM jobs WHERE id = ?1", params![refjob.id]);
        assert!(
            raw2.is_err(),
            "raw delete of a referenced job must fail the FK constraint too"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- ADR-031 L2: the source stamp on the insert, and the delete's nulling ---------------

    /// The three lineage columns of a job.
    fn stamp_columns(conn: &Connection, id: &str) -> (Option<String>, Option<String>, Option<String>) {
        conn.query_row("SELECT source_ref, source_job_id, source_note FROM jobs WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap()
    }

    fn job_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0)).unwrap()
    }

    /// ADR-031 §5: the one INSERT writes each of the three states, the returned `Job` carries them,
    /// and `create_job_conn` writes None (the ~50 existing callers are unchanged). The id is `f(ref)`,
    /// recomputed; a ref whose job does not exist keeps the ref with a NULL id (§5's deleted-between
    /// case) instead of failing the FK. A stamp `columns` refuses leaves no job. **Atomic by
    /// construction:** a temp trigger aborts any UPDATE of the stamp columns, so a create that wrote
    /// its stamp by a later UPDATE would fail here with its row already inserted and unstamped.
    /// NEGATIVE CONTROL (`ctl:insert_atomic`): INSERT without the three columns, then
    /// `UPDATE jobs SET source_ref = …` → the trigger aborts it → the Recorded create is red.
    #[test]
    fn create_job_with_source_conn_writes_the_stamp_in_its_one_insert() {
        let (conn, dir) = test_db();
        conn.execute_batch(
            "CREATE TEMP TRIGGER no_stamp_update BEFORE UPDATE OF source_ref, source_job_id, source_note ON jobs \
             BEGIN SELECT RAISE(ABORT, 'the stamp is written by the INSERT, never by an UPDATE'); END;",
        )
        .unwrap();
        let none = create_job_conn(&conn, "plain", "! HF", None, None).unwrap();
        assert_eq!(stamp_columns(&conn, &none.id), (None, None, None));
        assert_eq!((none.source_ref, none.source_job_id, none.source_note), (None, None, None));

        let goat_ref = crate::lineage::LineageRef::parse_canonical(&format!("job:{}/goat:1", none.id)).unwrap();
        let rec = SourceStamp::recorded(&goat_ref).unwrap();
        let child = create_job_with_source_conn(&conn, "child", "! HF", None, None, &rec).expect("[ctl:insert_atomic]");
        let want_ref = format!("job:{}/goat:1", none.id);
        assert_eq!(stamp_columns(&conn, &child.id), (Some(want_ref.clone()), Some(none.id.clone()), None));
        assert_eq!((child.source_ref.as_deref(), child.source_job_id.as_deref()), (Some(want_ref.as_str()), Some(none.id.as_str())));

        let un = create_job_with_source_conn(&conn, "un", "! HF", None, None, &SourceStamp::unrecorded("atom 3 lies 1e-1 Å")).unwrap();
        assert_eq!(stamp_columns(&conn, &un.id), (None, None, Some("atom 3 lies 1e-1 Å".into())));

        let gone = SourceStamp::recorded(&crate::lineage::LineageRef::parse_canonical("job:gone/scan:2").unwrap()).unwrap();
        let orphan = create_job_with_source_conn(&conn, "orphan", "! HF", None, None, &gone).unwrap();
        assert_eq!(stamp_columns(&conn, &orphan.id), (Some("job:gone/scan:2".into()), None, None), "§5: ref kept, no 787");

        let before = job_count(&conn);
        let too_long = SourceStamp::Unrecorded { note: "x".repeat(501) };
        assert!(matches!(
            create_job_with_source_conn(&conn, "t", "! HF", None, None, &too_long),
            Err(AppError::Internal(_))
        ));
        assert_eq!(job_count(&conn), before, "a refused stamp leaves no job behind");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Verifier LOW-1 of L1: `SourceStamp::Recorded`'s fields are public, so the insert refuses a
    /// hand-built Recorded whose ref is not canonical, or whose id is not `f(ref)`, before anything
    /// is written. NEGATIVE CONTROLS: drop the `parse_canonical` check from `SourceStamp::columns`
    /// (`ctl:columns_canonical`) → the `scan:007` job is inserted → red; drop the id check
    /// (`ctl:columns_id`) → the foreign-id job is inserted → red.
    #[test]
    fn the_insert_refuses_a_hand_built_recorded_stamp() {
        let (conn, dir) = test_db();
        let src = create_job_conn(&conn, "src", "! HF", None, None).unwrap();
        let other = create_job_conn(&conn, "other", "! HF", None, None).unwrap();
        let before = job_count(&conn);
        let hand_built = |source_ref: String, id: Option<String>| SourceStamp::Recorded { source_ref, source_job_id: id };
        for (stamp, ctl) in [
            (hand_built(format!("job:{}/scan:007", src.id), Some(src.id.clone())), "ctl:columns_canonical"),
            (hand_built(format!("job:{}/mode:6:0.3", src.id), Some(src.id.clone())), "ctl:columns_canonical"),
            (hand_built(format!("job:{}", src.id), Some(other.id.clone())), "ctl:columns_id"),
            (hand_built("molecule:m".into(), Some(src.id.clone())), "ctl:columns_id"),
        ] {
            let r = create_job_with_source_conn(&conn, "t", "! HF", None, None, &stamp);
            assert!(matches!(r, Err(AppError::Internal(_))), "[{ctl}] {stamp:?}: {r:?}");
        }
        assert_eq!(job_count(&conn), before, "no refused stamp left a job");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// ADR-031 §6: deleting a source job nulls its derived jobs' `source_job_id`, keeps their
    /// `source_ref` (and an Unrecorded sibling's note), deletes no other job, and succeeds. NEGATIVE
    /// CONTROL (`ctl:delete_nulls_source`): a raw `DELETE` without the nulling fails with SQLite 787
    /// (the FK has no `ON DELETE` action) — shown here — and removing the nulling line from
    /// `delete_job_conn` turns the delete below into that same 787 → red.
    #[test]
    fn deleting_a_source_nulls_the_id_and_keeps_the_ref() {
        let (conn, dir) = test_db();
        let src = create_job_conn(&conn, "TS", "! OptTS", None, None).unwrap();
        let r = crate::lineage::LineageRef::parse_canonical(&format!("job:{}/mode:6:+0.3", src.id)).unwrap();
        let child = create_job_with_source_conn(&conn, "fwd", "! Opt", None, None, &SourceStamp::recorded(&r).unwrap()).unwrap();
        let noted = create_job_with_source_conn(&conn, "edited", "! Opt", None, None, &SourceStamp::unrecorded("atom 1 lies")).unwrap();
        assert_eq!(child.source_job_id.as_deref(), Some(src.id.as_str()));

        let raw = conn.execute("DELETE FROM jobs WHERE id = ?1", params![src.id]);
        match raw {
            Err(rusqlite::Error::SqliteFailure(e, _)) => assert_eq!(e.extended_code, 787, "{e:?}"),
            other => panic!("a raw delete of a source must fail the FK: {other:?}"),
        }

        let before = job_count(&conn);
        delete_job_conn(&conn, &src.id).expect("[ctl:delete_nulls_source] the delete succeeds");
        assert_eq!(job_count(&conn), before - 1, "only the source row is gone");
        let want = format!("job:{}/mode:6:+0.3", src.id);
        assert_eq!(stamp_columns(&conn, &child.id), (Some(want), None, None), "the ref stays, the id is gone");
        assert_eq!(stamp_columns(&conn, &noted.id), (None, None, Some("atom 1 lies".into())), "a note is untouched");
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- reparse_job (B/1) : re-parse a completed job & retire the stale error --------

    /// Fixtures dir (checked-in ORCA artifacts). Same root the results.rs tests use.
    fn fixtures() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    /// Build a `completed` job carrying a parse-failure `error_message`, with a real
    /// (checked-in ethane Opt+Freq) `.property.txt` + input laid out in its own job_dir.
    /// This is the exact on-disk shape `reparse_job` re-parses.
    fn completed_job_with_parse_error(conn: &Connection, root: &std::path::Path) -> String {
        let input = std::fs::read_to_string(
            fixtures().join("property_optfreq_ethane.input.inp"),
        )
        .unwrap();
        let job = create_job_conn(conn, "ethane reparse", &input, None, None).unwrap();
        let job_dir = root.join(format!("jobdir-{}", &job.id));
        std::fs::create_dir_all(&job_dir).unwrap();
        std::fs::copy(
            fixtures().join("property_optfreq_ethane.property.txt"),
            job_dir.join("input.property.txt"),
        )
        .unwrap();
        std::fs::copy(fixtures().join("property_optfreq_ethane.input.inp"), job_dir.join("input.inp"))
            .unwrap();
        set_job_dir_conn(conn, &job.id, job_dir.to_str().unwrap()).unwrap();
        finalize_job_conn(conn, &job.id, JobStatus::Completed, None).unwrap();
        set_job_parse_error_conn(
            conn,
            &job.id,
            "results parse failed: mayer: malformed Mayer bond orders: non-positive bond order",
        )
        .unwrap();
        job.id
    }

    #[test]
    fn reparse_advances_to_parsed_and_clears_the_stale_error() {
        let (conn, dir) = test_db();
        let id = completed_job_with_parse_error(&conn, &dir);

        // Precondition: the job is stuck `completed` WITH a recorded parse failure.
        let before = get_job_conn(&conn, &id).unwrap();
        assert_eq!(before.status, JobStatus::Completed);
        assert!(before.error_message.is_some());

        let after = reparse_job_conn(&conn, &id).unwrap();
        // The fixed parser succeeds → status advances and the stale reason is retired.
        assert_eq!(after.status, JobStatus::Parsed);
        assert_eq!(after.error_message, None, "a successful re-parse must clear the error");
        // The returned record equals a fresh read (the command returns the reloaded row).
        assert_eq!(get_job_conn(&conn, &id).unwrap().error_message, None);
        // The authoritative energy was written (ADR-012 overwrite, mirrors the finish path).
        assert!(after.energy.is_some(), "authoritative energy stored on parse");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// BITE: a re-parse that STILL fails must NOT clear the error — it re-records it. A
    /// naive "clear on every reparse" would wrongly go green (retire a live failure). Here
    /// the job_dir has a `.property.txt` whose geometry cannot be verified against a
    /// DIFFERENT input, so `parse_and_store` returns `ParseFailed`.
    #[test]
    fn reparse_that_still_fails_keeps_the_error_not_cleared() {
        let (conn, dir) = test_db();
        // A job whose INPUT geometry is a single He atom, but whose job_dir holds the
        // 8-atom ethane `.property.txt` — the property verify fails loudly (mismatch).
        let mismatched_input = "! r2SCAN-3c Opt\n* xyz 0 1\nHe 0 0 0\n*\n";
        let job = create_job_conn(&conn, "mismatch", mismatched_input, None, None).unwrap();
        let job_dir = dir.join(format!("jobdir-{}", &job.id));
        std::fs::create_dir_all(&job_dir).unwrap();
        std::fs::copy(
            fixtures().join("property_optfreq_ethane.property.txt"),
            job_dir.join("input.property.txt"),
        )
        .unwrap();
        set_job_dir_conn(&conn, &job.id, job_dir.to_str().unwrap()).unwrap();
        finalize_job_conn(&conn, &job.id, JobStatus::Completed, None).unwrap();
        set_job_parse_error_conn(&conn, &job.id, "results parse failed: original reason").unwrap();

        let after = reparse_job_conn(&conn, &job.id).unwrap();
        // Still completed, and the error is PRESENT (re-recorded), never cleared.
        assert_eq!(after.status, JobStatus::Completed);
        assert!(
            after.error_message.is_some(),
            "a re-parse that fails must NOT clear the error (clear-on-success only)"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The REAL failed codeine-cation re-opt (`91cd2f6c…`): its output.out prints
    /// `B( 10-O , 18-C ) : -0.1016` (a valid negative Mayer BO), which the OLD guard
    /// rejected — driving the whole results-parse to `ParseFailed` and stamping the job
    /// `completed` with `results parse failed: mayer: … non-positive bond order -0.1016 …`.
    /// After the Part A fix, `reparse_job` on the REAL job_dir must: succeed (→ `parsed`),
    /// store the Mayer table WITH the exact -0.1016 entry, leave the final geometry intact,
    /// and clear the stale error. Ignored: reads the real ~MB job dir from ~/.local/share
    /// and (if orca_path is set) may spawn orca_2json for orbitals (non-fatal either way).
    #[test]
    #[ignore = "reads the real codeine re-opt job dir 91cd2f6c… from ~/.local/share"]
    fn real_codeine_reparse_clears_error_and_stores_negative_mayer() {
        let src = format!(
            "{}/.local/share/orcastudio/jobs/91cd2f6c-75ed-450a-9e8c-de10884017e4",
            std::env::var("HOME").unwrap()
        );
        if !std::path::Path::new(&src).join("input.property.txt").exists() {
            eprintln!("skipping: real codeine job dir 91cd2f6c… not present");
            return;
        }
        let (conn, dir) = test_db();
        let input = std::fs::read_to_string(std::path::Path::new(&src).join("input.inp")).unwrap();
        let job = create_job_conn(&conn, "codeine reparse", &input, None, None).unwrap();
        // Copy the real artifacts (property + input + output.out at minimum) into a job_dir.
        let job_dir = dir.join(format!("jobdir-{}", &job.id));
        std::fs::create_dir_all(&job_dir).unwrap();
        for f in ["input.property.txt", "input.inp", "output.out", "input_trj.xyz", "input.hess"] {
            let s = std::path::Path::new(&src).join(f);
            if s.exists() {
                std::fs::copy(&s, job_dir.join(f)).unwrap();
            }
        }
        set_job_dir_conn(&conn, &job.id, job_dir.to_str().unwrap()).unwrap();
        finalize_job_conn(&conn, &job.id, JobStatus::Completed, None).unwrap();
        set_job_parse_error_conn(
            &conn,
            &job.id,
            "results parse failed: mayer: malformed Mayer bond orders: non-positive bond order -0.1016 for B(10, 18)",
        )
        .unwrap();

        let after = reparse_job_conn(&conn, &job.id).unwrap();
        assert_eq!(after.status, JobStatus::Parsed, "the fixed parser must succeed on real data");
        assert_eq!(after.error_message, None, "the stale error must clear");

        let r = crate::results::read_job_results(&conn, &job.id).unwrap().unwrap();
        let mayer = r.mayer_bond_orders.as_ref().expect("Mayer table stored");
        let neg = mayer
            .iter()
            .find(|b| b.i == 10 && b.j == 18)
            .expect("the B(10,18) O-C through-space pair is stored");
        assert!(
            (neg.order - (-0.1016)).abs() < 1e-4,
            "the negative BO is stored EXACTLY, not abs()'d or dropped: got {}",
            neg.order
        );
        // Geometry untouched: 46-atom codeine cation, elements present and non-empty.
        assert!(!r.final_geometry.elements.is_empty(), "final geometry intact");
        eprintln!(
            "real codeine reparse: {} Mayer bonds, B(10,18)={} Eh, E={:?}",
            mayer.len(),
            neg.order,
            r.final_energy_eh
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Dispatch of the job commands (unit 5.3 B1 Part B) ---------------------------------
    // `submit_job` and `cancel_job` need an `AppHandle` (no Tauri test harness here), so — as
    // `local_backend`'s cancel-guard test — these pin the shape of their bodies in the source.

    /// The body of `fn <name>` in `src`, up to its closing brace at column 0.
    fn fn_body<'a>(src: &'a str, signature: &str) -> &'a str {
        let start = src.find(signature).unwrap_or_else(|| panic!("{signature} exists"));
        &src[start..start + src[start..].find("\n}\n").expect("the fn ends")]
    }

    /// A submit with no target is this machine's: `Backend::for_submit(None)` is the local backend,
    /// and `submit_job`'s local arm calls the local submit and nothing of the remote path (no ssh,
    /// no in-flight guard, no blocking task). NEGATIVE CONTROL: make `for_submit`'s `None` arm
    /// build `Backend::Ssh` → red ("None is the local backend").
    #[test]
    fn a_submit_with_no_target_never_reaches_the_ssh_path() {
        let backend = include_str!("../execution_backend.rs");
        let for_submit = fn_body(backend, concat!("pub fn ", "for_submit("));
        let none_arm = &for_submit[for_submit.find("None =>").expect("a None arm")..];
        let none_arm = &none_arm[..none_arm.find('\n').unwrap()];
        assert!(none_arm.contains("Backend::Local(LocalBackend::new(app))"), "None is the local backend: {none_arm}");

        let src = include_str!("jobs.rs");
        let submit = fn_body(src, concat!("pub async fn ", "submit_job("));
        let local = &submit[submit.find("Backend::Local(local) =>").expect("a local arm")..submit.find("Backend::Ssh(").expect("an ssh arm")];
        assert!(local.contains("local.submit(&job)"), "the local arm submits locally");
        assert!(local.contains("Ok(None)"), "and answers null, as before the target existed");
        for remote in ["ssh", "remote", "InFlight", "spawn_blocking", ".await"] {
            assert!(!local.contains(remote), "the local arm reaches `{remote}`");
        }
    }

    /// ADR-024 o22.14.7, the shell pinned in the source (no `AppHandle`-free seam exists for it):
    /// `cancel_job` runs its per-job body, [`cancel_one_job`], **inside `spawn_blocking`**, and that
    /// body is `cancel_job_core` through `with_poller` with the shared `dispatch_cancel`; neither
    /// claims a guard — no `guarded_blocking`, no `acquire` — since the core claims it (`try_acquire`
    /// remote, `acquire` local); a pre-claimed guard would turn every remote cancel into `Pending`
    /// and every local one into a conflict. One awaited call; the backend comes from the job the core
    /// read; neither reads anything itself. `undo_cancel` is a shell over `revoke_cancel_core` with no
    /// guard. And o21.5's pin, retargeted to the guarded path: in `cancel_guarded_or_record` the
    /// claim precedes the one read that acts, and the dispatch acts on it. (The behaviour is tested
    /// on the cores: `poller::cancel::tests`.) The per-job body is extracted for ADR-027 M4's "Cancel
    /// Claude's jobs", which runs the same one (`commands::mcp`'s pin).
    /// NEGATIVE CONTROLS: a guard claimed in the shell before the task (`.acquire(&id)?`) → red;
    /// the body called outside `spawn_blocking` → red; the guarded read moved above the `acquire` in
    /// `cancel_guarded_or_record` → red.
    #[test]
    fn cancel_job_runs_the_core_off_the_ipc_thread_and_claims_no_guard_itself() {
        let src = include_str!("jobs.rs");
        let shell = fn_body(src, concat!("pub async fn ", "cancel_job("));
        let at = |needle: &str| shell.find(needle).unwrap_or_else(|| panic!("cancel_job has `{needle}`"));
        let (spawn, body) = (at("tauri::async_runtime::spawn_blocking(move ||"), at(concat!("cancel_one_", "job(&app, &id)")));
        assert!(spawn < body, "the per-job body runs inside spawn_blocking");
        let one = fn_body(src, concat!("pub(crate) fn ", "cancel_one_job("));
        let at_one = |needle: &str| one.find(needle).unwrap_or_else(|| panic!("cancel_one_job has `{needle}`"));
        let (poller, core) = (at_one(concat!("with_", "poller(app, |poller|")), at_one(concat!("cancel_job_", "core(poller, id,")));
        assert!(poller < core, "the core runs with the app's poller");
        for forbidden in [concat!("guarded_", "blocking"), concat!(".acq", "uire("), concat!("try_", "acquire("), concat!("get_job_", "conn(")] {
            assert!(!shell.contains(forbidden), "cancel_job contains `{forbidden}`");
            assert!(!one.contains(forbidden), "cancel_one_job contains `{forbidden}`");
        }
        assert_eq!(shell.matches(".await").count(), 1, "one awaited call, the blocking task");
        assert!(one.contains("dispatch_cancel(app, job)"), "the dispatch is the shared one");
        let dispatch = fn_body(src, concat!("pub(crate) fn ", "dispatch_cancel("));
        assert!(dispatch.contains("Backend::for_job(app.clone(), &job)?"), "the backend comes from the job the core read");

        let undo = fn_body(src, concat!("pub fn ", "undo_cancel("));
        assert!(undo.contains(concat!("revoke_cancel_", "core(poller.db, poller.memory, poller.remote, poller.sink, &id)")), "{undo}");
        assert!(!undo.contains(concat!(".acq", "uire(")), "Undo takes no guard");

        let guarded = fn_body(src, concat!("pub(crate) fn ", "cancel_guarded_or_record("));
        let at = |needle: &str| guarded.find(needle).unwrap_or_else(|| panic!("cancel_guarded_or_record has `{needle}`"));
        assert_eq!(guarded.matches("get_job_conn(").count(), 1, "the guarded path has exactly one read, the one that acts");
        let (claim, read, dispatch) = (at("in_flight.acquire(id)?"), at("get_job_conn("), at("dispatch(job)?"));
        assert!(claim < read && read < dispatch, "claim, then the read that acts, then the dispatch on it");
    }

    /// Verifier LOW-3 (Anton: unregister): no command sets an arbitrary status — the generic setter
    /// could mark a live remote job anything. `update_job_status_conn` stays for internal
    /// transitions. NEGATIVE CONTROL: register `update_job_status` again → red.
    #[test]
    fn no_command_sets_an_arbitrary_job_status() {
        let lib = include_str!("../lib.rs");
        let handlers = &lib[lib.find("generate_handler![").expect("the handler list")..];
        assert!(!handlers.contains(concat!("update_job_", "status")), "update_job_status is registered");
        assert!(!include_str!("jobs.rs").contains(concat!("pub fn update_job_", "status(")), "the command fn is gone");
    }
}
