//! The core of `get_profile` (ADR-032 §4, §5, §7; ADR-027 §7 amendment, ADR-032 §9): reads each
//! member's row and the bounded head and tail of its `output.out`, runs the pure profile core
//! ([`crate::profile::compute_profile`]) and renders the answer.
//!
//! **Read-only, one lock hold (ADR-032 §5).** The member rows are read in **one** statement under
//! **one** hold of the `DbState` lock ([`member_rows_conn`]), so no re-parse can write between two
//! rows. The guard is dropped before any file is read; then each member's `output.out` is read
//! **bounded** (rule #5): the first ≤ [`OUTPUT_HEAD_MAX_BYTES`] by a capped forward read
//! ([`read_head`]), the last ≤ [`OUTPUT_TAIL_MAX_BYTES`] by `local_backend::read_tail` (seek from
//! the end), both lossy UTF-8. A file that does not read reaches the core as `None` — the core
//! refuses it as `NoOutputHead` / `NoOutputTail` — never as an empty string. Nothing is written and
//! no ORCA run is started.
//!
//! **The row (ADR-032 §2; key paths confirmed against `results::ParsedResults`, which carries no
//! serde rename).** `jobs.title`, `jobs.status`, `jobs.input_content`, `jobs.job_dir`,
//! `results.free_energy_g_eh`, `results.imaginary_count`, and from `results.data_json` via
//! `json_extract` (never the whole blob, which holds the mode matrices): `$.final_geometry.elements`,
//! `$.converged`, `$.earlier_not_converged`, `$.frequencies.scale_factor`,
//! `$.thermochemistry.temperature_k`. A `data_json` that is not valid JSON reads as all-absent (each
//! fact then refuses the member by name), not as a failed statement. Every value is read as SQLite
//! gives it and mapped fail-closed ([`flag`], [`real`], [`scale_factor`]): an unknown status string,
//! a non-0/1 flag or a non-number is `None` (refused), and a scale factor of an unexpected type is
//! `NaN` (refused), never "absent" (which the core admits).
//!
//! **The answer (ADR-032 §4).** [`ProfileView`]: a text `table` (kcal/mol to 2 decimals), then the
//! structured part at full precision (Eh as `serde_json` writes it, the shortest round-trip). Each
//! distinct job is listed **once** in `jobs` (job id, title clipped to [`TITLE_MAX_BYTES`] on a char
//! boundary, role, G, imaginary-mode count — all facts of the job, one role per job by the core's
//! rule), and each point names its members by `job_index` and `count`, so a spectator that sits in
//! every point is not repeated. The served profile carries `refused: null`. The serialised answer is
//! checked against [`RESULT_CAP_BYTES`] ([`within_cap`]): over it, the call is a `TooLarge` tool
//! error with the size, never cut mid-table.
//!
//! **A refusal is a result, not a tool error (ADR-032 Part B amendment).** A refused request or
//! profile is served as a **successful** [`RefusedView`] through the same path and cap:
//! `{refused: "request" | "profile", profile: null, refusal_count, refusals, refusals_truncated}`,
//! no profile number in it. Each [`RefusalEntry`] keeps identity apart from the reason:
//! `point_indices` (0-based), `job_ids` (at most [`REFUSAL_JOB_IDS_MAX`], each through `echo`) with
//! `job_id_count`, and `problem` — the reason alone, quoting no label, zero or job id, cut to
//! `REFUSAL_MAX_BYTES` ([`refusal_of`]). [`check_echo_bounds`] runs first and reports every over-long
//! job id, label or zero by position; then the core's `validate`, whose problems carry the point
//! index where they were found (at most two per entry). The list is cut only at an entry boundary,
//! maximally, against the served envelope ([`refused_view`]). Tool errors are unchanged: `rmcp`'s
//! argument errors, `TooLarge` and an internal fault keep the 600-byte cut and the 200-byte echo.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use rusqlite::types::Value as SqlValue;
use rusqlite::{params_from_iter, Connection};
use serde::Serialize;

use super::{clip, echo, result_text, size_of_text, within_cap, ToolError, ECHO_MAX_BYTES, REFUSAL_MAX_BYTES, RESULT_CAP_BYTES};
use crate::commands::settings::DbState;
use crate::error::AppError;
use crate::local_backend::read_tail;
use crate::models::job::JobStatus;
use crate::profile::{
    compute_profile, validate, MemberFacts, PointKind, Profile, ProfileConstants, ProfileError, ProfileRequest, Role,
    SpanResult, LABEL_MAX_CHARS, OUTPUT_HEAD_MAX_BYTES, OUTPUT_TAIL_MAX_BYTES,
};

/// A job title in the answer is cut to this many serialised bytes, on a char boundary (ADR-032 §4).
pub const TITLE_MAX_BYTES: usize = 60;

/// One member's row as read under the lock: its facts without the file reads, and its directory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemberRow {
    pub facts: MemberFacts,
    pub job_dir: Option<String>,
}

/// `data_json` as `json_extract` may read it: NULL when it is not valid JSON.
const VALID_DATA: &str = "CASE WHEN json_valid(r.data_json) THEN r.data_json END";

/// The member rows of `job_ids`, read in **one** statement (ADR-032 §2, §5). A job with no row is
/// absent from the map (the core refuses it as `UnknownJob`); a job with no results row has its
/// results facts `None`.
pub fn member_rows_conn(conn: &Connection, job_ids: &[&str]) -> Result<HashMap<String, MemberRow>, ToolError> {
    if job_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; job_ids.len()].join(", ");
    let sql = format!(
        "SELECT j.id, j.title, j.status, j.input_content, j.job_dir, r.free_energy_g_eh, r.imaginary_count, \
         json_extract({VALID_DATA}, '$.final_geometry.elements'), json_extract({VALID_DATA}, '$.converged'), \
         json_extract({VALID_DATA}, '$.earlier_not_converged'), json_extract({VALID_DATA}, '$.frequencies.scale_factor'), \
         json_extract({VALID_DATA}, '$.thermochemistry.temperature_k') \
         FROM jobs j LEFT JOIN results r ON r.job_id = j.id WHERE j.id IN ({placeholders})"
    );
    let app = |e: rusqlite::Error| ToolError::App(AppError::from(e));
    let mut stmt = conn.prepare(&sql).map_err(app)?;
    let rows = stmt
        .query_map(params_from_iter(job_ids.iter()), |row| {
            let id: String = row.get(0)?;
            let status: String = row.get(2)?;
            let facts = MemberFacts {
                title: row.get(1)?,
                status: JobStatus::from_db(&status).ok(),
                input_content: row.get(3)?,
                free_energy_g_eh: real(row.get(5)?),
                imaginary_count: match row.get(6)? {
                    SqlValue::Integer(n) => u32::try_from(n).ok(),
                    _ => None,
                },
                final_geometry_elements: match row.get(7)? {
                    SqlValue::Text(t) => serde_json::from_str::<Vec<String>>(&t).ok(),
                    _ => None,
                },
                converged: flag(row.get(8)?),
                earlier_not_converged: flag(row.get(9)?),
                scale_factor: scale_factor(row.get(10)?),
                temperature_k: real(row.get(11)?),
                output_head: None,
                output_tail: None,
            };
            Ok((id, MemberRow { facts, job_dir: row.get(4)? }))
        })
        .map_err(app)?;
    rows.collect::<Result<HashMap<_, _>, _>>().map_err(app)
}

/// A JSON boolean as `json_extract` gives it (1 / 0); anything else is not established.
fn flag(v: SqlValue) -> Option<bool> {
    match v {
        SqlValue::Integer(1) => Some(true),
        SqlValue::Integer(0) => Some(false),
        _ => None,
    }
}

/// A number; anything else is not established.
fn real(v: SqlValue) -> Option<f64> {
    match v {
        SqlValue::Real(f) => Some(f),
        SqlValue::Integer(n) => Some(n as f64),
        _ => None,
    }
}

/// The scale factor: absent is `None` (the core admits it), a number is itself, and anything else
/// is `NaN`, which the core refuses — an unreadable value never passes as "absent".
fn scale_factor(v: SqlValue) -> Option<f64> {
    match v {
        SqlValue::Null => None,
        other => Some(real(other).unwrap_or(f64::NAN)),
    }
}

/// The first ≤ `max_bytes` of `path`: a capped forward read, never the whole file (rule #5).
pub fn read_head(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?.take(max_bytes).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The bounded head and tail of `<job_dir>/output.out`, each `None` when it does not read (no
/// directory, no file, an I/O error). `before_read` is called before the file is opened (the tests
/// check the lock is free there; production passes a no-op).
pub fn output_ends(job_dir: Option<&str>, before_read: &dyn Fn()) -> (Option<String>, Option<String>) {
    let Some(dir) = job_dir else { return (None, None) };
    let path = Path::new(dir).join("output.out");
    before_read();
    let head = read_head(&path, OUTPUT_HEAD_MAX_BYTES).ok();
    let tail = read_tail(&path, OUTPUT_TAIL_MAX_BYTES).ok();
    (head, tail)
}

/// `get_profile`: the caller's strings bounded, the request's own checks, the member rows under one
/// lock hold, the files after it is released, the core, the rendering. See the module docs.
pub fn get_profile_with(db: &DbState, req: &ProfileRequest, before_read: &dyn Fn()) -> Result<ProfileAnswer, ToolError> {
    // A malformed request is refused before anything is read; an over-long string before the core
    // sees it at all.
    let over_long = check_echo_bounds(req);
    if !over_long.is_empty() {
        return refused_view(RefusedKind::Request, over_long).map(ProfileAnswer::Refused);
    }
    if let Err(problems) = validate(req) {
        return refusal_of(ProfileError::Input(problems), req);
    }
    let mut ids: Vec<&str> = Vec::new();
    for m in req.points.iter().flat_map(|p| &p.members) {
        if !ids.contains(&m.job_id.as_str()) {
            ids.push(m.job_id.as_str());
        }
    }
    let conn = db.lock().map_err(ToolError::App)?;
    let rows = member_rows_conn(&conn, &ids)?;
    drop(conn);

    let facts: HashMap<String, MemberFacts> = rows
        .into_iter()
        .map(|(id, row)| {
            let (output_head, output_tail) = output_ends(row.job_dir.as_deref(), before_read);
            (id, MemberFacts { output_head, output_tail, ..row.facts })
        })
        .collect();
    match compute_profile(req, &facts) {
        Ok(profile) => within_cap(render(&profile), RESULT_CAP_BYTES).map(ProfileAnswer::Served),
        Err(e) => refusal_of(e, req),
    }
}

/// The caller's strings stay bounded before the core reads them: a job id of at most
/// `ECHO_MAX_BYTES` bytes, a label and the zero of at most the core's 80 characters. **Every**
/// over-long field is reported, by position — its point index in `point_indices`, its member index
/// or `zero` named in `problem` — and none is quoted. A non-empty result is the whole `refused:
/// "request"` list: `validate` does not run.
pub fn check_echo_bounds(req: &ProfileRequest) -> Vec<RefusalEntry> {
    let label_rule = format!("a label is 1 to {LABEL_MAX_CHARS} characters");
    let mut out = Vec::new();
    for (i, p) in req.points.iter().enumerate() {
        if p.label.chars().count() > LABEL_MAX_CHARS {
            out.push(RefusalEntry::new(vec![i], &[], &label_rule));
        }
        for (k, m) in p.members.iter().enumerate() {
            if m.job_id.len() > ECHO_MAX_BYTES {
                out.push(RefusalEntry::new(vec![i], &[], &format!("member {k}: a job id is at most {ECHO_MAX_BYTES} bytes")));
            }
        }
    }
    if req.zero.as_ref().is_some_and(|z| z.chars().count() > LABEL_MAX_CHARS) {
        out.push(RefusalEntry::new(Vec::new(), &[], &format!("zero: {label_rule}")));
    }
    out
}

/// A [`ProfileError`] as `get_profile` serves it: the request's problems or the profile's refusals
/// as a **successful** refused answer, one [`RefusalEntry`] per problem in the core's order; an
/// internal error stays a tool error (an app fault, not a refusal). A request problem's entry is
/// its point indices (at most two), its job id when it has one, and its reason. A core refusal's
/// entry maps each of its labels to the point's index — labels are unique once `validate` passes —
/// and carries [`crate::profile::Refusal::reason`], **never** its Display, which leads with the
/// labels and could lose the reason to the 600-byte cut.
pub fn refusal_of(e: ProfileError, req: &ProfileRequest) -> Result<ProfileAnswer, ToolError> {
    let (kind, entries) = match e {
        ProfileError::Input(problems) => {
            let entries = problems
                .iter()
                .map(|p| RefusalEntry::new(p.point_indices(), p.job_id().as_slice(), &p.to_string()))
                .collect();
            (RefusedKind::Request, entries)
        }
        ProfileError::Refused(refusals) => {
            let index_of: HashMap<&str, usize> = req.points.iter().enumerate().map(|(i, p)| (p.label.as_str(), i)).collect();
            let mut entries = Vec::with_capacity(refusals.len());
            for r in &refusals {
                let indices = r
                    .point_labels()
                    .into_iter()
                    .map(|l| index_of.get(l).copied())
                    .collect::<Option<Vec<usize>>>()
                    .ok_or_else(|| ToolError::App(AppError::Internal("get_profile: a refusal names a point the request does not hold".into())))?;
                entries.push(RefusalEntry::new(indices, &r.job_ids(), &r.reason()));
            }
            (RefusedKind::Profile, entries)
        }
        ProfileError::Internal(why) => return Err(ToolError::App(AppError::Internal(format!("get_profile: {why}")))),
    };
    refused_view(kind, entries).map(ProfileAnswer::Refused)
}

/// The refused answer: the entries taken in order **while the next one keeps the served result**
/// — measured with its final `refusals_truncated` and `refusal_count` — within [`RESULT_CAP_BYTES`],
/// so the cut is at an entry boundary and maximal (the next entry would not have fitted), with
/// `refusals_truncated` set and the full `refusal_count`. The first entry always fits
/// ([`REFUSAL_ENTRY_MAX_BYTES`]); `within_cap` stays the post-condition on the whole.
pub fn refused_view(kind: RefusedKind, entries: Vec<RefusalEntry>) -> Result<RefusedView, ToolError> {
    let count = entries.len();
    let envelope = |refusals: Vec<RefusalEntry>, truncated: bool| RefusedView {
        refused: kind,
        profile: (),
        refusal_count: count,
        refusals,
        refusals_truncated: truncated,
    };
    // Compact JSON: k entries add their own bytes and k − 1 commas to the empty envelope.
    let empty = |truncated: bool| result_text(&envelope(Vec::new(), truncated)).map(|t| size_of_text(&t));
    let (empty_cut, empty_whole) = (empty(true)?, empty(false)?);
    let mut taken_bytes = 0usize;
    let mut taken = 0usize;
    for e in &entries {
        let bytes = size_of_text(&result_text(e)?);
        let next = taken + 1;
        let base = if next < count { empty_cut } else { empty_whole };
        if base + taken_bytes + bytes + (next - 1) > RESULT_CAP_BYTES {
            break;
        }
        taken_bytes += bytes;
        taken = next;
    }
    let mut entries = entries;
    entries.truncate(taken);
    within_cap(envelope(entries, taken < count), RESULT_CAP_BYTES)
}

// ----- the answer -----

/// `get_profile`'s answer: the profile, or the refusal list — both **successful** results, served
/// through the same path and cap (ADR-032 Part B amendment). A reader tests `refused`: `null` on a
/// served profile, `"profile"` or `"request"` on a refusal.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ProfileAnswer {
    Served(ProfileView),
    Refused(RefusedView),
}

/// What was refused: the declaration itself, or a profile the declaration names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RefusedKind {
    Request,
    Profile,
}

/// A refusal entry quotes at most this many job ids (`job_id_count` states how many it is about).
pub const REFUSAL_JOB_IDS_MAX: usize = 8;

/// One entry serialises to at most this many bytes: 40 point indices, [`REFUSAL_JOB_IDS_MAX`] ids
/// echoed to ≤ 200 serialised bytes each and a `problem` cut to `REFUSAL_MAX_BYTES` (600), with the
/// keys, ≈ 2,397 bytes; a request entry is smaller. So the first entry always fits the cap.
pub const REFUSAL_ENTRY_MAX_BYTES: usize = 2_400;

/// One refusal: where (0-based point indices; job ids, each through `echo`) apart from why. Arrays
/// are empty where none applies.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RefusalEntry {
    pub point_indices: Vec<usize>,
    /// The first [`REFUSAL_JOB_IDS_MAX`] job ids, each cut to `ECHO_MAX_BYTES` by `echo`.
    pub job_ids: Vec<String>,
    /// How many job ids the refusal is about (more than `job_ids` holds when it was cut).
    pub job_id_count: usize,
    /// The reason alone — no label, zero or job id — cut to `REFUSAL_MAX_BYTES` by `clip`.
    pub problem: String,
}

impl RefusalEntry {
    /// An entry with every caller string bounded: at most [`REFUSAL_JOB_IDS_MAX`] ids, each echoed,
    /// and the problem clipped.
    pub fn new(point_indices: Vec<usize>, job_ids: &[&str], problem: &str) -> RefusalEntry {
        RefusalEntry {
            point_indices,
            job_ids: job_ids.iter().take(REFUSAL_JOB_IDS_MAX).map(|id| echo(id)).collect(),
            job_id_count: job_ids.len(),
            problem: clip(problem, REFUSAL_MAX_BYTES).0,
        }
    }
}

/// A refused profile or request: no profile number in it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RefusedView {
    pub refused: RefusedKind,
    /// Always `null`: a refusal is never readable as a profile.
    pub profile: (),
    /// Every refusal the core gathered, whether or not all are listed.
    pub refusal_count: usize,
    /// Whole entries, in the core's order, as many as fit the cap.
    pub refusals: Vec<RefusalEntry>,
    /// Fewer entries than `refusal_count`.
    pub refusals_truncated: bool,
}

/// One distinct job of the profile.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobView {
    pub job_id: String,
    /// `jobs.title`, cut to [`TITLE_MAX_BYTES`] (ending in `…` when cut).
    pub title: Option<String>,
    pub title_truncated: bool,
    pub role: Role,
    /// The job's stored G, Eh.
    pub g_eh: f64,
    pub imaginary_count: u32,
}

/// A point's member: an index into [`ProfileView::jobs`] and its equivalents.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemberRef {
    pub job_index: usize,
    pub count: u32,
}

/// One point: ORCA's 1 atm ΔG, each correction term and the corrected ΔG (the core's `PointRow`,
/// its members as references).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PointView {
    pub label: String,
    pub kind: PointKind,
    pub members: Vec<MemberRef>,
    pub g_point_eh: f64,
    pub dg_1atm_kcal: f64,
    pub dn: i64,
    pub dn_solv: i64,
    pub corr_1m_kcal: f64,
    pub corr_solv_kcal: f64,
    pub dg_kcal: f64,
    pub imaginary_modes: u32,
    pub warnings: Vec<String>,
}

/// `get_profile`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileView {
    /// Always `null` on a served profile (a refusal sets it; [`ProfileAnswer`]).
    pub refused: (),
    /// The profile as text: a header line, one line per point (kcal/mol to 2 decimals) and the span.
    pub table: Vec<String>,
    pub zero: String,
    pub method_signature: String,
    pub basis: &'static str,
    pub constants: ProfileConstants,
    pub jobs: Vec<JobView>,
    pub points: Vec<PointView>,
    pub span: SpanResult,
}

/// The header line of [`ProfileView::table`].
pub const TABLE_HEADER: &str = "point | kind | ΔG(1 atm) | Δn | corr 1M | Δn_solv | corr [S] | ΔG (kcal/mol)";

/// The core's [`Profile`] as `get_profile` serves it.
pub fn render(p: &Profile) -> ProfileView {
    let mut jobs: Vec<JobView> = Vec::new();
    let mut points = Vec::new();
    for row in &p.points {
        let mut members = Vec::new();
        for m in &row.members {
            let job_index = match jobs.iter().position(|j| j.job_id == m.job_id) {
                Some(i) => i,
                None => {
                    let (title, title_truncated) = match &m.title {
                        Some(t) => {
                            let (t, cut) = clip(t, TITLE_MAX_BYTES);
                            (Some(t), cut)
                        }
                        None => (None, false),
                    };
                    jobs.push(JobView {
                        job_id: m.job_id.clone(),
                        title,
                        title_truncated,
                        role: m.role,
                        g_eh: m.g_eh,
                        imaginary_count: m.imaginary_count,
                    });
                    jobs.len() - 1
                }
            };
            members.push(MemberRef { job_index, count: m.count });
        }
        points.push(PointView {
            label: row.label.clone(),
            kind: row.kind,
            members,
            g_point_eh: row.g_point_eh,
            dg_1atm_kcal: row.dg_1atm_kcal,
            dn: row.dn,
            dn_solv: row.dn_solv,
            corr_1m_kcal: row.corr_1m_kcal,
            corr_solv_kcal: row.corr_solv_kcal,
            dg_kcal: row.dg_kcal,
            imaginary_modes: row.imaginary_modes,
            warnings: row.warnings.clone(),
        });
    }
    ProfileView {
        refused: (),
        table: table(p),
        zero: p.zero.clone(),
        method_signature: p.method_signature.clone(),
        basis: p.basis,
        constants: p.constants.clone(),
        jobs,
        points,
        span: p.span.clone(),
    }
}

/// The text table: kcal/mol to 2 decimals.
fn table(p: &Profile) -> Vec<String> {
    let kind = |k: PointKind| match k {
        PointKind::Min => "min",
        PointKind::Ts => "ts",
    };
    let mut lines = vec![TABLE_HEADER.to_string()];
    for r in &p.points {
        lines.push(format!(
            "{} | {} | {:.2} | {} | {:.2} | {} | {:.2} | {:.2}",
            r.label,
            kind(r.kind),
            r.dg_1atm_kcal,
            r.dn,
            r.corr_1m_kcal,
            r.dn_solv,
            r.corr_solv_kcal,
            r.dg_kcal
        ));
    }
    lines.push(match (&p.span.span, &p.span.reason) {
        (Some(s), _) => format!("span {:.2} kcal/mol: TDTS {}, TDI {} ({})", s.span_kcal, s.tdts, s.tdi, p.span.definition),
        (None, Some(why)) => format!("span: none, {why}"),
        (None, None) => "span: none".to_string(),
    });
    lines
}
