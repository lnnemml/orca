//! What a job requested and whether its stored result qualifies for `SI_geometries/` (ADR-021 B12
//! amendment, items 5 and 6). Pure: input text and stored values in, verdicts out.
//!
//! **Every keyword test is a whole token, ignoring ASCII case**, with the tokenizer the NEB and GOAT
//! predicates already use (`results::bang_lines_have_token`: a `!` line split on every
//! non-alphanumeric character), so `OptTSx` is not `OptTS` and `MDCI` is not `MD`. Blocks are found
//! the way the SOLVATOR predicate finds `%solvator` (`results::has_percent_block`).
//!
//! **A `#` comment is not a keyword here.** The SI predicates — `kind` ([`requests_optts`]),
//! `method` ([`method_of`]), IRC / MD ([`is_irc`], [`is_md`]) and `constrained`
//! ([`has_geom_constraints`]) — cut each line at its first `#` before tokenising
//! ([`without_comments`]), so `! Opt # OptTS` is `min` and `method` carries no comment. The shared
//! `results::bang_lines_have_token` (and so `input_has_neb` / `input_is_goat`, which route parsing)
//! does **not** strip comments; that difference is known and left as it is.
//!
//! **The stored verdict carries the selection.** The parser gives no convergence verdict to a scan,
//! a NEB, GOAT or SOLVATOR, so "`converged == true`" already leaves them out, and no list of Opt
//! keywords can silently drop a `! COpt` or a `NormalOpt` job. IRC and MD are excluded by their
//! keywords; a scan spec, a NEB keyword or GOAT exclude too, belt and braces.

use serde::Deserialize;

use crate::parse::relaxscan::parse_scan_spec;
use crate::results::{bang_lines_have_token, has_percent_block, input_has_neb, input_is_goat, FinalGeometry};

/// What a qualifying job's optimisation searched for (M5): the search **requested**, not a verified
/// character — the README says to check `n_imag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A `!` line has `OptTS`.
    Ts,
    /// Any other qualifying job (a `! Opt`, `! COpt`, `NormalOpt`, …).
    Min,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Ts => "ts",
            Kind::Min => "min",
        }
    }
}

/// The three values the SI export reads from a stored `results.data_json`: the convergence verdict,
/// the final geometry (Å) and the thermochemistry temperature. A narrow view, so a row written by an
/// older parser (a field it did not have yet) still reads — an absent field is `None`, never a guess.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct StoredView {
    #[serde(default)]
    pub converged: Option<bool>,
    #[serde(default)]
    pub final_geometry: Option<FinalGeometry>,
    #[serde(default)]
    thermochemistry: Option<ThermoView>,
}

#[derive(Debug, Clone, Deserialize)]
struct ThermoView {
    temperature_k: f64,
}

impl StoredView {
    /// Read the view from a stored `data_json`. A text that is not a JSON object of this shape is an
    /// error (a corrupt row is reported, not read as "no verdict").
    pub fn parse(data_json: &str) -> Result<StoredView, String> {
        serde_json::from_str(data_json).map_err(|e| format!("its stored results cannot be read: {e}"))
    }

    /// `T_K`: `thermochemistry.temperature_k`, or `None` when there is no thermochemistry.
    pub fn temperature_k(&self) -> Option<f64> {
        self.thermochemistry.as_ref().map(|t| t.temperature_k)
    }
}

/// `input_content` with each line cut at its first `#` (an ORCA comment runs to the end of the
/// line — the rule `results::has_percent_block` already applies).
pub fn without_comments(input_content: &str) -> String {
    input_content.lines().map(|l| l.split('#').next().unwrap_or("")).collect::<Vec<_>>().join("\n")
}

/// `method` (item 5): every `!` line, the leading `!` removed, comments cut, trimmed, joined by one
/// space.
pub fn method_of(input_content: &str) -> String {
    input_content
        .lines()
        .filter_map(|l| l.split('#').next().unwrap_or("").trim_start().strip_prefix('!'))
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a `!` line has the `OptTS` token outside a comment.
pub fn requests_optts(input_content: &str) -> bool {
    bang_lines_have_token(&without_comments(input_content), "OptTS")
}

/// An IRC run: `IRC` on a `!` line, or a `%irc` block, outside a comment.
pub fn is_irc(input_content: &str) -> bool {
    bang_lines_have_token(&without_comments(input_content), "IRC") || has_percent_block(input_content, "irc")
}

/// The 0-based index of the first line of a second job — a line whose text starts with `$`
/// (`$new_job`), after leading blanks — or `None` for a one-job input. A `$` after a `#` is in a
/// comment and does not count: such a line starts with `#`. The one rule of `get_job`'s header view
/// (`mcp/tools/header_view.rs`, which shows nothing from that line on) and of the IRC sources (ADR-029
/// E8, `mcp/resolve.rs`, which refuse a multi-step IRC job).
pub fn second_job_line(input_content: &str) -> Option<usize> {
    input_content.split('\n').position(|l| l.trim_start().starts_with('$'))
}

/// A molecular-dynamics run: `MD` on a `!` line, or a `%md` block, outside a comment.
pub fn is_md(input_content: &str) -> bool {
    bang_lines_have_token(&without_comments(input_content), "MD") || has_percent_block(input_content, "md")
}

/// Whether `text` holds `token` as a whole token, ignoring ASCII case (split on every
/// non-alphanumeric character — `results::bang_lines_have_token`'s rule, on any text).
fn has_token(text: &str, token: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.eq_ignore_ascii_case(token))
}

/// `constrained` (item 5): a `%geom` block holds a `Constraints` token. The `%geom` region runs from
/// its opener to the next `%` block opener, or to a line starting with `!` or `*` (a keyword line or
/// the coordinates), whichever comes first; `#` comments are ignored, as in `has_percent_block`. So
/// `%geom Constraints {B 0 1 C} end end`, a multi-line `%geom`, and `%geom MaxIter 50 end %scf … end`
/// all read as ORCA writes them, and a `Constraints` word outside `%geom` (another block, a comment)
/// does not count.
pub fn has_geom_constraints(input_content: &str) -> bool {
    let mut in_geom = false;
    for line in input_content.lines() {
        let code = line.split('#').next().unwrap_or("");
        let start = code.trim_start();
        if start.starts_with('!') || start.starts_with('*') {
            in_geom = false;
            continue;
        }
        let mut parts = code.split('%');
        let before_any_opener = parts.next().unwrap_or("");
        if in_geom && has_token(before_any_opener, "Constraints") {
            return true;
        }
        for after in parts {
            let word_len = after.chars().take_while(char::is_ascii_alphanumeric).count();
            in_geom = after[..word_len].eq_ignore_ascii_case("geom");
            if in_geom && has_token(&after[word_len..], "Constraints") {
                return true;
            }
        }
    }
    false
}

/// Whether a job's stored result qualifies for `SI_geometries/` (item 6): status `parsed`, the stored
/// verdict `converged == true`, a non-empty final geometry, not IRC / MD, and — belt and braces —
/// not a scan (`parse_scan_spec`), a NEB or GOAT.
pub fn qualifies(status: &str, input_content: &str, view: Option<&StoredView>) -> bool {
    let Some(view) = view else { return false };
    let has_geometry = view.final_geometry.as_ref().is_some_and(|g| !g.elements.is_empty());
    status == "parsed"
        && view.converged == Some(true)
        && has_geometry
        && !is_irc(input_content)
        && !is_md(input_content)
        && parse_scan_spec(input_content).is_none()
        && !input_has_neb(input_content)
        && !input_is_goat(input_content)
}

/// `kind` (item 6, M5): `ts` when a `!` line has `OptTS`, else `min` — for a qualifying job only;
/// `None` for every other job.
pub fn kind_of(qualifying: bool, input_content: &str) -> Option<Kind> {
    qualifying.then(|| if requests_optts(input_content) { Kind::Ts } else { Kind::Min })
}
