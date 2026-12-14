//! Stable SI codes — the PURE CORE (ADR-021 B12 amendment, item 2). No database, no filesystem, no
//! clock: the code type and its one rendering, the prefix rule, the plan the "For SI…" dialog shows,
//! and the numbering of new codes, each a function of rows the caller has already read. The writes —
//! the seed import and the assignment transaction — are `commands::si_codes_store`.
//!
//! **A cited code never changes and is never issued twice.** The table is insert-only by the
//! database (schema v30's triggers); this module adds the rules that decide *which* code a new job
//! gets:
//! - A code is `"{prefix}-{number:03}"`, wider above 999 ([`SiCode`]). Only the canonical spelling
//!   parses, so a code is never re-rendered to a string other than the one cited.
//! - New codes go per **top-level unit** of the export: each direct sub-group of the exported root,
//!   and the root itself for its own jobs ([`SiUnit`]). Every unit holding a codable job without a
//!   code needs a prefix.
//! - **The per-unit rule** (N-MED-1 option i): unit U may take prefix P only if U already holds P in a
//!   coded job of its own subtree, or no existing job outside U's subtree holds P. A sibling in the
//!   same export is outside; a reserved row (its job deleted) holds nothing. So a fully coded
//!   sibling's prefix cannot be taken by a new unit, and two studies never merge into one numbering.
//! - Two units may share a prefix only if every one of them already holds it.
//! - A prefix with no row at all starts a new numbering at `-001` and must be confirmed as new (the
//!   dialog's tick, HIGH-1), so an export run before the seed cannot re-number a cited study.
//! - A new code's number is the prefix's maximum over **every** row (reserved rows included) plus one,
//!   in folder order.
//!
//! Every refusal happens before any write and names the unit or prefix ([`SiRefusal`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use serde::Serialize;

use crate::error::AppError;

/// The longest prefix the v30 CHECK accepts.
pub const MAX_PREFIX_LEN: usize = 8;

/// The largest number the v30 CHECK accepts.
pub const MAX_NUMBER: u32 = 999_999_999;

/// A code prefix: 1–8 characters of `[A-Z0-9]`, the v30 CHECK's rule.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Prefix(String);

impl Prefix {
    /// A prefix as the user typed it: upper-cased (ASCII only, so `ß` cannot turn into `SS`), then
    /// checked. `None` if it is not 1–8 of `[A-Z0-9]` after that.
    pub fn normalise(typed: &str) -> Option<Prefix> {
        Prefix::exact(&typed.to_ascii_uppercase())
    }

    /// A prefix exactly as written, no case folding: what a stored row or a cited code holds.
    pub fn exact(text: &str) -> Option<Prefix> {
        let legal = (1..=MAX_PREFIX_LEN).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        legal.then(|| Prefix(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Prefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A code: a prefix and a number in `1..=999_999_999`. Displayed `"{prefix}-{number:03}"` — `E1-001`,
/// `E1-1000` above 999. The fields are private so every value holds the v30 CHECKs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SiCode {
    prefix: Prefix,
    number: u32,
}

impl SiCode {
    /// `None` if `number` is outside `1..=999_999_999`.
    pub fn new(prefix: Prefix, number: u32) -> Option<SiCode> {
        (1..=MAX_NUMBER).contains(&number).then_some(SiCode { prefix, number })
    }

    /// The canonical parser (item 2, Seeding): `^([A-Z0-9]{1,8})-([0-9]{3,9})$`, number ≥ 1, and the
    /// text must be exactly what [`Display`](fmt::Display) renders — so `E1-01`, `E1-0001`, `E1-000`
    /// and `e1-001` are refused rather than read as `E1-001`.
    pub fn parse_canonical(text: &str) -> Option<SiCode> {
        let (prefix, digits) = text.split_once('-')?;
        let prefix = Prefix::exact(prefix)?;
        if !(3..=9).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let code = SiCode::new(prefix, digits.parse().ok()?)?;
        (code.to_string() == text).then_some(code)
    }

    pub fn prefix(&self) -> &Prefix {
        &self.prefix
    }

    pub fn number(&self) -> u32 {
        self.number
    }
}

impl fmt::Display for SiCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{:03}", self.prefix, self.number)
    }
}

/// Whether a job of this status can be coded: anything but a draft (item 2: a draft never is).
pub fn is_codable(status: &str) -> bool {
    status != "draft"
}

/// One job of a unit's subtree, as the caller read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiUnitJob {
    pub job_id: String,
    pub status: String,
}

/// A top-level unit of an SI export (item 2, Terms): a direct sub-group of the exported root, or the
/// root itself for the jobs filed directly in it. `unit_id` is the group's id (the root's own id for
/// its direct jobs), `name` the group's name, and `jobs` **in folder order** — new codes are numbered
/// in that order: for a sub-group, every job of its subtree; for the root, **its direct jobs only**
/// (its sub-groups' jobs are theirs). A job is in exactly one unit ([`check_disjoint`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiUnit {
    pub unit_id: String,
    pub name: String,
    pub jobs: Vec<SiUnitJob>,
}

/// One stored code row, and whether its job is still in `jobs` (a row whose job is gone is a
/// **reserved** row: it keeps its code from being issued again, and holds no prefix for the rule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCode {
    pub job_id: String,
    pub code: SiCode,
    pub job_exists: bool,
}

/// A code to insert: the job and the code it gets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NewCode {
    pub job_id: String,
    pub code: String,
}

/// Why the export refuses to assign codes. Every variant is decided before any write and names the
/// unit (its id and name) or the prefix.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SiRefusal {
    #[error("unknown export unit {unit_id:?}: it is neither the exported group nor one of its direct sub-groups")]
    UnknownUnit { unit_id: String },

    #[error("job {job_id} is in two export units ({first_unit_id} and {second_unit_id}); a job belongs to exactly one")]
    JobInTwoUnits { job_id: String, first_unit_id: String, second_unit_id: String },

    #[error("\"{unit_name}\" ({unit_id}) has {uncoded} job(s) without a code and no prefix was given")]
    MissingPrefix { unit_id: String, unit_name: String, uncoded: usize },

    #[error("\"{unit_name}\" ({unit_id}): prefix {given:?} is not 1-8 characters of A-Z and 0-9")]
    MalformedPrefix { unit_id: String, unit_name: String, given: String },

    #[error(
        "\"{unit_name}\" ({unit_id}) cannot take prefix {prefix}: job {holder_job_id} ({holder_code}) outside this \
         group already holds it and no job inside does, so the two would share one numbering"
    )]
    PrefixHeldOutside { unit_id: String, unit_name: String, prefix: Prefix, holder_job_id: String, holder_code: SiCode },

    #[error("prefix {prefix} was given to {} groups ({}) and not every one of them already holds it", unit_ids.len(), unit_ids.join(", "))]
    PrefixShared { prefix: Prefix, unit_ids: Vec<String> },

    #[error(
        "prefix {prefix} has no codes yet, so numbering would start at {prefix}-001; confirm it as a new numbering \
         (if this study was numbered before, import its INDEX.csv first)"
    )]
    NewPrefixNotConfirmed { prefix: Prefix },

    #[error("prefix {prefix} has no number left below 1000000000")]
    NumbersExhausted { prefix: Prefix },
}

impl From<SiRefusal> for AppError {
    fn from(refusal: SiRefusal) -> Self {
        AppError::Invalid(refusal.to_string())
    }
}

/// An existing job holding a prefix, and its code.
#[derive(Debug, Clone, Copy)]
struct Holder<'a> {
    job_id: &'a str,
    code: &'a SiCode,
}

/// What the stored rows say, indexed once for the rule and the plan.
struct CodeIndex<'a> {
    units: &'a [SiUnit],
    /// The code of each coded job.
    code_of: HashMap<&'a str, &'a SiCode>,
    /// The unit whose subtree holds each job of the export.
    unit_of: HashMap<&'a str, usize>,
    /// The largest number of every prefix with a row (reserved rows included).
    max_number: HashMap<&'a Prefix, u32>,
    /// The existing jobs holding each prefix, with their codes, in row order.
    holders: HashMap<&'a Prefix, Vec<Holder<'a>>>,
}

impl<'a> CodeIndex<'a> {
    fn new(units: &'a [SiUnit], stored: &'a [StoredCode]) -> CodeIndex<'a> {
        let mut index = CodeIndex { units, code_of: HashMap::new(), unit_of: HashMap::new(), max_number: HashMap::new(), holders: HashMap::new() };
        for (u, unit) in units.iter().enumerate() {
            for job in &unit.jobs {
                index.unit_of.insert(job.job_id.as_str(), u);
            }
        }
        for row in stored {
            index.code_of.insert(row.job_id.as_str(), &row.code);
            let max = index.max_number.entry(row.code.prefix()).or_insert(0);
            *max = (*max).max(row.code.number());
            if row.job_exists {
                index.holders.entry(row.code.prefix()).or_default().push(Holder { job_id: row.job_id.as_str(), code: &row.code });
            }
        }
        index
    }

    /// The codable jobs of unit `u` with no code, in folder order.
    fn uncoded(&self, u: usize) -> Vec<&'a str> {
        self.units[u].jobs.iter().filter(|j| is_codable(&j.status) && !self.code_of.contains_key(j.job_id.as_str())).map(|j| j.job_id.as_str()).collect()
    }

    /// How many coded jobs of unit `u` hold each prefix.
    fn held(&self, u: usize) -> BTreeMap<&'a Prefix, usize> {
        let mut held = BTreeMap::new();
        for job in &self.units[u].jobs {
            if let Some(code) = self.code_of.get(job.job_id.as_str()) {
                *held.entry(code.prefix()).or_insert(0) += 1;
            }
        }
        held
    }

    fn holds(&self, u: usize, prefix: &Prefix) -> bool {
        self.units[u].jobs.iter().any(|j| self.code_of.get(j.job_id.as_str()).is_some_and(|c| c.prefix() == prefix))
    }

    /// The per-unit rule: `Ok` if unit `u` may take `prefix`, else the first existing job outside
    /// `u`'s subtree that holds it.
    fn may_take(&self, u: usize, prefix: &Prefix) -> Result<(), Holder<'a>> {
        if self.holds(u, prefix) {
            return Ok(());
        }
        let outside = self.holders.get(prefix).into_iter().flatten().copied().find(|h| self.unit_of.get(h.job_id) != Some(&u));
        match outside {
            Some(holder) => Err(holder),
            None => Ok(()),
        }
    }

    /// The refusal of unit `u` taking `prefix`, which `holder` holds outside it: the one text the
    /// export and the dialog's typed-prefix check both give.
    fn held_outside(&self, u: usize, prefix: Prefix, holder: Holder<'_>) -> SiRefusal {
        SiRefusal::PrefixHeldOutside {
            unit_id: self.units[u].unit_id.clone(),
            unit_name: self.units[u].name.clone(),
            prefix,
            holder_job_id: holder.job_id.to_string(),
            holder_code: holder.code.clone(),
        }
    }

    /// Whether `prefix` has no row at all, reserved rows included: a first code would start a new
    /// numbering.
    fn is_new(&self, prefix: &Prefix) -> bool {
        !self.max_number.contains_key(prefix)
    }
}

/// Refuse units that overlap: a job listed in two units would let one unit "hold" another's prefix
/// (the per-unit rule reads holdings by unit) and be numbered by whichever came first. The units of
/// a real export cannot overlap (a job lives in one group, the root unit holds only the root's own
/// jobs); this keeps the core from trusting that.
pub fn check_disjoint(units: &[SiUnit]) -> Result<(), SiRefusal> {
    let mut unit_of: HashMap<&str, &str> = HashMap::new();
    for unit in units {
        for job in &unit.jobs {
            if let Some(first) = unit_of.insert(job.job_id.as_str(), unit.unit_id.as_str()) {
                return Err(SiRefusal::JobInTwoUnits { job_id: job.job_id.clone(), first_unit_id: first.to_string(), second_unit_id: unit.unit_id.clone() });
            }
        }
    }
    Ok(())
}

/// Validate the requested prefixes and number every codable job that has no code yet (item 2).
///
/// - `units`: the export's top-level units, in folder order, each with its subtree's jobs in folder
///   order;
/// - `stored`: every `si_codes` row, with whether its job exists;
/// - `prefixes`: `unit_id → prefix` as typed (upper-cased here); an entry for a unit with no uncoded
///   job is ignored;
/// - `new_prefixes`: the prefixes confirmed as new numberings (upper-cased here); an entry that
///   already has rows is ignored.
///
/// Returns the codes to insert in folder order, or the first refusal, in this order: a job in two
/// units ([`check_disjoint`]); an unknown unit id; per unit in order, a missing prefix, a malformed one, the per-unit rule; a prefix shared
/// by units that do not all hold it; a new prefix not confirmed; a prefix out of numbers.
pub fn plan_new_codes(
    units: &[SiUnit],
    stored: &[StoredCode],
    prefixes: &BTreeMap<String, String>,
    new_prefixes: &[String],
) -> Result<Vec<NewCode>, SiRefusal> {
    check_disjoint(units)?;
    let index = CodeIndex::new(units, stored);
    if let Some(unknown) = prefixes.keys().find(|id| !units.iter().any(|u| &u.unit_id == *id)) {
        return Err(SiRefusal::UnknownUnit { unit_id: unknown.clone() });
    }

    // Per unit: which prefix its uncoded jobs take.
    let mut chosen: Vec<(usize, Prefix, Vec<&str>)> = Vec::new();
    for (u, unit) in units.iter().enumerate() {
        let uncoded = index.uncoded(u);
        if uncoded.is_empty() {
            continue;
        }
        let Some(typed) = prefixes.get(&unit.unit_id) else {
            return Err(SiRefusal::MissingPrefix { unit_id: unit.unit_id.clone(), unit_name: unit.name.clone(), uncoded: uncoded.len() });
        };
        let Some(prefix) = Prefix::normalise(typed) else {
            return Err(SiRefusal::MalformedPrefix { unit_id: unit.unit_id.clone(), unit_name: unit.name.clone(), given: typed.clone() });
        };
        if let Err(holder) = index.may_take(u, &prefix) {
            return Err(index.held_outside(u, prefix, holder));
        }
        chosen.push((u, prefix, uncoded));
    }

    // Two units on one prefix: only if each already holds it.
    let mut takers: BTreeMap<&Prefix, Vec<usize>> = BTreeMap::new();
    for (u, prefix, _) in &chosen {
        takers.entry(prefix).or_default().push(*u);
    }
    for (prefix, us) in &takers {
        if us.len() > 1 && !us.iter().all(|u| index.holds(*u, prefix)) {
            return Err(SiRefusal::PrefixShared { prefix: (*prefix).clone(), unit_ids: us.iter().map(|u| units[*u].unit_id.clone()).collect() });
        }
    }

    // A first row of a prefix needs the explicit yes.
    let confirmed: BTreeSet<String> = new_prefixes.iter().map(|p| p.to_ascii_uppercase()).collect();
    if let Some(prefix) = takers.keys().find(|p| index.is_new(p) && !confirmed.contains(p.as_str())) {
        return Err(SiRefusal::NewPrefixNotConfirmed { prefix: (*prefix).clone() });
    }

    // Number in folder order, each prefix continuing from its maximum over every row.
    let mut next: HashMap<Prefix, u32> = HashMap::new();
    let mut codes = Vec::new();
    for (_, prefix, uncoded) in &chosen {
        for job_id in uncoded {
            let last = next.get(prefix).copied().unwrap_or_else(|| index.max_number.get(prefix).copied().unwrap_or(0));
            let code = last.checked_add(1).and_then(|n| SiCode::new(prefix.clone(), n)).ok_or_else(|| SiRefusal::NumbersExhausted { prefix: prefix.clone() })?;
            next.insert(prefix.clone(), code.number());
            codes.push(NewCode { job_id: job_id.to_string(), code: code.to_string() });
        }
    }
    Ok(codes)
}

/// A prefix a unit could take, as the dialog shows it: whether the per-unit rule allows it, the job
/// outside the unit that blocks it if not, and whether it would start a new numbering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub prefix: Prefix,
    pub allowed: bool,
    pub blocked_by_job: Option<String>,
    pub new: bool,
}

/// Where a unit's proposed prefix comes from, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalReason {
    /// The prefix most used by the unit's coded jobs (ties → the lexicographically smallest).
    MostUsed { count: usize },
    /// `"E"` + the first run of ASCII digits in the group's name.
    FromGroupName,
    /// The group's name holds no ASCII digit, and no job of the unit is coded.
    NoDigitsInName,
    /// `"E"` + the name's first digit run is longer than 8 characters.
    FromGroupNameTooLong { candidate: String },
    /// `"E"` + the name's first digit run is held outside the unit.
    FromGroupNameNotAllowed { prefix: Prefix, blocked_by_job: String },
}

/// A prefix the unit's coded jobs hold, and how many of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeldPrefix {
    pub prefix: Prefix,
    pub count: usize,
}

/// One unit of the plan `si_export_plan` serves (read-only, advisory: the export re-checks
/// everything in its own transaction).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnitPlan {
    pub unit_id: String,
    pub name: String,
    pub codable: usize,
    pub coded: usize,
    pub uncoded: usize,
    pub held: Vec<HeldPrefix>,
    pub proposal: Option<Candidate>,
    pub reason: ProposalReason,
}

/// The plan of every unit, in the order given (item 2: the proposal per unit).
pub fn plan_units(units: &[SiUnit], stored: &[StoredCode]) -> Vec<UnitPlan> {
    let index = CodeIndex::new(units, stored);
    units
        .iter()
        .enumerate()
        .map(|(u, unit)| {
            let codable = unit.jobs.iter().filter(|j| is_codable(&j.status)).count();
            let uncoded = index.uncoded(u).len();
            let held = index.held(u);
            let (proposal, reason) = propose(&index, u, &held);
            UnitPlan {
                unit_id: unit.unit_id.clone(),
                name: unit.name.clone(),
                codable,
                coded: codable - uncoded,
                uncoded,
                held: held.iter().map(|(p, n)| HeldPrefix { prefix: (*p).clone(), count: *n }).collect(),
                proposal,
                reason,
            }
        })
        .collect()
}

/// Item 2's proposal for unit `u`.
fn propose(index: &CodeIndex<'_>, u: usize, held: &BTreeMap<&Prefix, usize>) -> (Option<Candidate>, ProposalReason) {
    // BTreeMap order is ascending, so on a tie `max_by_key` must not win: take the first maximum.
    let most_used = held.iter().fold(None::<(&Prefix, usize)>, |best, (p, n)| match best {
        Some((_, m)) if m >= *n => best,
        _ => Some((*p, *n)),
    });
    if let Some((prefix, count)) = most_used {
        return (Some(candidate(index, u, prefix)), ProposalReason::MostUsed { count });
    }
    let digits: String = index.units[u].name.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return (None, ProposalReason::NoDigitsInName);
    }
    let text = format!("E{digits}");
    let Some(prefix) = Prefix::exact(&text) else {
        return (None, ProposalReason::FromGroupNameTooLong { candidate: text });
    };
    let found = candidate(index, u, &prefix);
    match &found.blocked_by_job {
        Some(job) => (None, ProposalReason::FromGroupNameNotAllowed { prefix, blocked_by_job: job.clone() }),
        None => (Some(found), ProposalReason::FromGroupName),
    }
}

fn candidate(index: &CodeIndex<'_>, u: usize, prefix: &Prefix) -> Candidate {
    let blocked_by_job = index.may_take(u, prefix).err().map(|h| h.job_id.to_string());
    Candidate { prefix: prefix.clone(), allowed: blocked_by_job.is_none(), blocked_by_job, new: index.is_new(prefix) }
}

/// Check a prefix the user typed for unit `unit_id` (the dialog, before it calls the export): the
/// same per-unit rule [`plan_new_codes`] applies ([`CodeIndex::may_take`]), so on the same stored
/// rows both give the same answer. Its caller is the `si_check_prefix` command.
pub fn check_candidate(units: &[SiUnit], stored: &[StoredCode], unit_id: &str, typed: &str) -> Result<Candidate, SiRefusal> {
    let Some(u) = units.iter().position(|unit| unit.unit_id == unit_id) else {
        return Err(SiRefusal::UnknownUnit { unit_id: unit_id.to_string() });
    };
    let Some(prefix) = Prefix::normalise(typed) else {
        return Err(SiRefusal::MalformedPrefix { unit_id: unit_id.to_string(), unit_name: units[u].name.clone(), given: typed.to_string() });
    };
    Ok(candidate(&CodeIndex::new(units, stored), u, &prefix))
}

#[cfg(test)]
mod tests;
