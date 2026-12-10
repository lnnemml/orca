//! The group tree as the MCP tools read it (ADR-027, B7 amendment, item 10; ADR-030 §2): each
//! group's chain up to its project, its path text, its direct sub-groups, and the ordered-token path
//! search. Pure: data in, data out, over the one `list_groups_conn` read the caller made. **No
//! filesystem** (ADR-019 Decision 0): a group is metadata.
//!
//! - **The chain** ([`GroupIndex::chain`]) is the walk root → … → the group over `parent_id`,
//!   bounded by the group count. Unlike the TS picker's `pathFrom` (`src/groups/destination.ts`),
//!   which treats a dangling parent as a root, it **refuses** a dangling parent or a cycle
//!   ([`TreeError`], "group hierarchy is corrupt") rather than serve a wrong path or project (rule
//!   #9). A deliberate divergence on corrupt data only: FK enforcement is on, and parity is claimed
//!   on well-formed trees.
//! - **The path** ([`GroupIndex::path_text`]) is the names root → group joined by [`PATH_SEPARATOR`]
//!   (`formatGroupPath`'s), cut by `clip` to [`GROUP_PATH_MAX_BYTES`] serialised bytes. Root first,
//!   so a cut keeps the project.
//! - **The search** ([`matches_path_query`]) is a port of `matchesPathQuery` (ADR-030 §2.2, F3): the
//!   query split on whitespace, each token a substring of some segment, both in their
//!   [`search_form`] (NFKC, then lower case), segment indices non-decreasing, greedy. Parity with the
//!   TS is claimed on `destination.test.ts`' fixtures only: the WebView's ICU and
//!   `unicode-normalization` may differ in Unicode version, and the whitespace sets differ: JS `\s`
//!   splits on U+FEFF, which Rust's `split_whitespace` does not, and Rust splits on U+0085 (NEL),
//!   which JS `\s` does not.

use std::collections::HashMap;

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

use super::tools::clip;
use crate::models::group::Group;

/// The separator of the displayed path (`destination.ts`' `PATH_SEPARATOR`).
pub const PATH_SEPARATOR: &str = " › ";

/// A path is cut to this many serialised bytes (escapes included): root first, so a cut keeps the
/// project; the group's own `name` still carries the leaf.
pub const GROUP_PATH_MAX_BYTES: usize = 360;

/// An id quoted in a [`TreeError`], in serialised bytes.
const ID_ECHO_MAX_BYTES: usize = 64;

/// Why a chain could not be walked. Every variant's message starts with "group hierarchy is
/// corrupt", except [`TreeError::Unknown`], which names an id that is not in the list.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TreeError {
    #[error("group hierarchy is corrupt: group {group}'s parent {parent} does not exist")]
    DanglingParent { group: String, parent: String },
    #[error("group hierarchy is corrupt: the parent chain of group {group} does not reach a top-level group within {bound} steps (a cycle)")]
    Cycle { group: String, bound: usize },
    #[error("group {group} is not in the group list")]
    Unknown { group: String },
}

fn echo_id(id: &str) -> String {
    clip(id, ID_ECHO_MAX_BYTES).0
}

/// The groups of one `list_groups_conn` read, indexed by id, with each group's direct sub-group
/// count.
pub struct GroupIndex<'a> {
    groups: &'a [Group],
    by_id: HashMap<&'a str, usize>,
    children: HashMap<&'a str, usize>,
}

impl<'a> GroupIndex<'a> {
    pub fn new(groups: &'a [Group]) -> GroupIndex<'a> {
        let by_id = groups.iter().enumerate().map(|(i, g)| (g.id.as_str(), i)).collect();
        let mut children: HashMap<&str, usize> = HashMap::new();
        for g in groups {
            if let Some(p) = &g.parent_id {
                *children.entry(p.as_str()).or_default() += 1;
            }
        }
        GroupIndex { groups, by_id, children }
    }

    /// The position of `id` in the list, if it is there.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    /// The number of direct sub-groups of `id` (`destination.ts`' `childCount`).
    pub fn child_count(&self, id: &str) -> usize {
        self.children.get(id).copied().unwrap_or(0)
    }

    /// The chain of the group at `at`: positions root → … → `at`. A walk longer than the group count
    /// has repeated a group, so it is a cycle.
    pub fn chain_at(&self, at: usize) -> Result<Vec<usize>, TreeError> {
        let bound = self.groups.len();
        let mut chain = vec![at];
        let mut current = at;
        while let Some(parent) = &self.groups[current].parent_id {
            let Some(&up) = self.by_id.get(parent.as_str()) else {
                return Err(TreeError::DanglingParent { group: echo_id(&self.groups[current].id), parent: echo_id(parent) });
            };
            if chain.len() >= bound {
                return Err(TreeError::Cycle { group: echo_id(&self.groups[at].id), bound });
            }
            chain.push(up);
            current = up;
        }
        chain.reverse();
        Ok(chain)
    }

    /// The chain of the group `id`.
    pub fn chain(&self, id: &str) -> Result<Vec<usize>, TreeError> {
        let at = self.position(id).ok_or_else(|| TreeError::Unknown { group: echo_id(id) })?;
        self.chain_at(at)
    }

    /// The project of a chain: its root's id.
    pub fn project_id(&self, chain: &[usize]) -> &'a str {
        // A chain holds at least its own group.
        chain.first().map(|&i| self.groups[i].id.as_str()).unwrap_or_default()
    }

    /// The chain's names joined by [`PATH_SEPARATOR`], cut to [`GROUP_PATH_MAX_BYTES`]; the flag
    /// says whether it was cut.
    pub fn path_text(&self, chain: &[usize]) -> (String, bool) {
        let names: Vec<&str> = chain.iter().map(|&i| self.groups[i].name.as_str()).collect();
        clip(&names.join(PATH_SEPARATOR), GROUP_PATH_MAX_BYTES)
    }
}

/// The search form of a string (`destination.ts`' `searchForm`): Unicode NFKC, then lower case.
/// NFKC folds `K⁺` to `K+` and `(DMF)ₙ` to `(DMF)n`, and composes a decomposed `й`.
pub fn search_form(s: &str) -> String {
    s.nfkc().collect::<String>().to_lowercase()
}

/// A query's tokens, each in its [`search_form`]. An empty or blank query has none.
pub fn query_tokens(query: &str) -> Vec<String> {
    search_form(query).split_whitespace().map(str::to_string).collect()
}

/// The ordered-token match over segments already in their [`search_form`]: each token is a
/// substring of the first segment at or after the previous token's (two tokens may share one).
/// Greedy is exact for this rule.
pub fn matches_tokens<S: AsRef<str>>(forms: &[S], tokens: &[String]) -> bool {
    let mut from = 0;
    for token in tokens {
        match (from..forms.len()).find(|&i| forms[i].as_ref().contains(token.as_str())) {
            Some(hit) => from = hit, // the same segment stays allowed for the next token
            None => return false,
        }
    }
    true
}

/// `matchesPathQuery` (ADR-030 §2.2): does the path `segments` match `query`? An empty query
/// matches everything.
pub fn matches_path_query(segments: &[&str], query: &str) -> bool {
    let forms: Vec<String> = segments.iter().map(|s| search_form(s)).collect();
    matches_tokens(&forms, &query_tokens(query))
}
