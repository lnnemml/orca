//! Folder order, the top-level units and the directory names of an SI export (ADR-021 B12
//! amendment, Terms and items 1 and 3). Pure: rows in, order and names out.
//!
//! - **Folder order** = tree pre-order from the root; inside a group, its own jobs first (by
//!   `created_at`, then id), then its sub-groups (by name in Unicode code-point order, then
//!   `created_at`, then id). It orders `INDEX.csv`, the `-N` suffixes and the numbering of new codes.
//! - **Top-level units**: the root itself for the jobs filed **directly** in it, then each direct
//!   sub-group of the root with its **whole subtree**. Every job of the export is in exactly one.
//! - **Names**: a group directory is `slug(name)` cut to [`SLUG_MAX`] bytes ([`cut_slug`]); siblings
//!   that collide take the smallest free `-N` ([`sibling_dir_names`]); a job directory is
//!   `{code}_{slug(title)}_{first 8 of id}` ([`job_dir_name`]). A slug is `[a-z0-9-]` only, never
//!   empty, so it can never equal a job directory (upper case and `_`), `SI_geometries`, a root
//!   file or `..`.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::commands::export_group::slugify;
use crate::commands::si_codes::{SiCode, SiUnit, SiUnitJob};

/// The longest group or title slug in a directory or file name, in bytes (item 3).
pub const SLUG_MAX: usize = 60;

/// A group row of the exported tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiGroup {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub created_at: String,
}

/// What the folder order needs of a job: its id, group, creation time and status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedJob {
    pub id: String,
    pub group_id: String,
    pub created_at: String,
    pub status: String,
}

/// One group of the exported tree, in folder order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub group_id: String,
    pub name: String,
    /// Group names from the exported root down to this group (the root's own name first).
    pub path_names: Vec<String>,
    /// The group's directory relative to the export root, `/`-separated; empty for the root.
    pub rel_dir: String,
    /// The index of this folder's parent in [`FolderTree::folders`]; `None` for the root.
    pub parent: Option<usize>,
    /// The top-level unit holding this group's jobs: 0 for the root, `i` for the root's `i`-th
    /// sub-group (1-based) and everything below it.
    pub unit: usize,
    /// This group's own jobs, in folder order, as indices into the jobs given to [`folder_tree`].
    pub jobs: Vec<usize>,
}

/// The exported tree in folder order: `folders[0]` is the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderTree {
    pub folders: Vec<Folder>,
}

impl FolderTree {
    /// Every job of the tree in folder order (indices into the jobs given to [`folder_tree`]), with
    /// the index of its folder.
    pub fn jobs_in_order(&self) -> Vec<(usize, usize)> {
        self.folders.iter().enumerate().flat_map(|(f, folder)| folder.jobs.iter().map(move |&j| (j, f))).collect()
    }

    /// The top-level units (Terms): the root's own jobs, then each direct sub-group with its whole
    /// subtree, each unit's jobs in folder order. `unit_id` is the group id (the root's own id for
    /// its direct jobs).
    pub fn units(&self, jobs: &[OrderedJob]) -> Vec<SiUnit> {
        let mut units: Vec<SiUnit> = Vec::new();
        for folder in &self.folders {
            if folder.unit == units.len() {
                units.push(SiUnit { unit_id: folder.group_id.clone(), name: folder.name.clone(), jobs: Vec::new() });
            }
            let unit = &mut units[folder.unit];
            unit.jobs.extend(folder.jobs.iter().map(|&j| SiUnitJob { job_id: jobs[j].id.clone(), status: jobs[j].status.clone() }));
        }
        units
    }
}

/// The exported tree from `root_id` in folder order, or `None` if `root_id` is not among `groups`.
/// Jobs whose group is not in the subtree are left out. A corrupt cycle cannot loop: a group is
/// visited once.
pub fn folder_tree(root_id: &str, groups: &[SiGroup], jobs: &[OrderedJob]) -> Option<FolderTree> {
    let root = groups.iter().find(|g| g.id == root_id)?;

    let mut children: HashMap<&str, Vec<&SiGroup>> = HashMap::new();
    for group in groups {
        if let Some(parent) = group.parent_id.as_deref() {
            children.entry(parent).or_default().push(group);
        }
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.created_at.cmp(&b.created_at)).then_with(|| a.id.cmp(&b.id)));
    }
    let mut own_jobs: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, job) in jobs.iter().enumerate() {
        own_jobs.entry(job.group_id.as_str()).or_default().push(j);
    }
    for list in own_jobs.values_mut() {
        list.sort_by(|&a, &b| jobs[a].created_at.cmp(&jobs[b].created_at).then_with(|| jobs[a].id.cmp(&jobs[b].id)));
    }

    let mut folders: Vec<Folder> = Vec::new();
    let mut visited: HashSet<&str> = HashSet::new();
    // Depth-first pre-order with an explicit stack of (group, parent folder index, directory name).
    let mut stack: Vec<(&SiGroup, Option<usize>, String)> = vec![(root, None, String::new())];
    while let Some((group, parent, dir_name)) = stack.pop() {
        if !visited.insert(group.id.as_str()) {
            continue;
        }
        let index = folders.len();
        let (path_names, rel_dir, unit) = match parent {
            None => (vec![group.name.clone()], String::new(), 0),
            Some(p) => {
                let up = &folders[p];
                let mut path = up.path_names.clone();
                path.push(group.name.clone());
                let rel = if up.rel_dir.is_empty() { dir_name } else { format!("{}/{dir_name}", up.rel_dir) };
                // A direct sub-group of the root opens its own unit; deeper groups share their ancestor's.
                let unit = if p == 0 { folders.iter().filter(|f| f.parent == Some(0)).count() + 1 } else { up.unit };
                (path, rel, unit)
            }
        };
        folders.push(Folder {
            group_id: group.id.clone(),
            name: group.name.clone(),
            path_names,
            rel_dir,
            parent,
            unit,
            jobs: own_jobs.get(group.id.as_str()).cloned().unwrap_or_default(),
        });
        let kids: Vec<&SiGroup> = children.get(group.id.as_str()).map(|k| k.iter().copied().filter(|g| !visited.contains(g.id.as_str())).collect()).unwrap_or_default();
        let names = sibling_dir_names(&kids.iter().map(|g| cut_slug(&slugify(&g.name)).to_string()).collect::<Vec<_>>());
        // Pushed in reverse so the first sibling is visited first.
        for (kid, name) in kids.into_iter().zip(names).rev() {
            stack.push((kid, Some(index), name));
        }
    }
    Some(FolderTree { folders })
}

/// A slug cut to [`SLUG_MAX`] bytes (item 3): at the last `-` within the first `SLUG_MAX + 1` bytes,
/// else hard at `SLUG_MAX`. A slug is ASCII without a leading, trailing or doubled `-`, so the cut
/// never splits a character, never ends in `-` and never empties it.
pub fn cut_slug(slug: &str) -> &str {
    if slug.len() <= SLUG_MAX || !slug.is_ascii() {
        return slug;
    }
    match slug[..=SLUG_MAX].rfind('-') {
        Some(at) if at > 0 => &slug[..at],
        _ => &slug[..SLUG_MAX],
    }
}

/// The directory names of siblings whose (cut) slugs are `slugs`, in folder order (item 3): a slug
/// not yet taken is its own name; a collision takes the smallest `N ≥ 2` such that `slug-N` is
/// neither a sibling's slug nor a name already given to an earlier sibling.
pub fn sibling_dir_names(slugs: &[String]) -> Vec<String> {
    let all: HashSet<&str> = slugs.iter().map(String::as_str).collect();
    let mut taken: HashSet<String> = HashSet::new();
    let mut names = Vec::with_capacity(slugs.len());
    for slug in slugs {
        let name = if taken.contains(slug) {
            let mut n = 2usize;
            loop {
                let candidate = format!("{slug}-{n}");
                if !all.contains(candidate.as_str()) && !taken.contains(&candidate) {
                    break candidate;
                }
                n += 1;
            }
        } else {
            slug.clone()
        };
        taken.insert(name.clone());
        names.push(name);
    }
    names
}

/// The first 8 characters of a job id (a canonical UUID's first group).
fn id_head(job_id: &str) -> String {
    job_id.chars().take(8).collect()
}

/// A job's directory (item 3): `{code}_{slug(title)}_{first 8 of id}`, the slug cut to `SLUG_MAX`.
pub fn job_dir_name(code: &SiCode, title: &str, job_id: &str) -> String {
    format!("{code}_{}_{}", cut_slug(&slugify(title)), id_head(job_id))
}

/// A geometry's file in `SI_geometries/` (item 6): `{code}_{slug(title)}_{job id}.xyz`, the slug cut
/// as in item 3 and the whole job id.
pub fn xyz_file_name(code: &SiCode, title: &str, job_id: &str) -> String {
    format!("{code}_{}_{job_id}.xyz", cut_slug(&slugify(title)))
}

/// Whether every character of a job id is safe in a file name (`[A-Za-z0-9-]`): the names above
/// embed it, so an id that is not is refused rather than written into a path.
pub fn is_path_safe_id(job_id: &str) -> bool {
    !job_id.is_empty() && job_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The group directory names per parent, for the post-condition's "unique per parent" (item 10).
pub fn dirs_by_parent(tree: &FolderTree) -> BTreeMap<Option<usize>, Vec<&str>> {
    let mut by_parent: BTreeMap<Option<usize>, Vec<&str>> = BTreeMap::new();
    for folder in tree.folders.iter().skip(1) {
        let leaf = folder.rel_dir.rsplit('/').next().unwrap_or(&folder.rel_dir);
        by_parent.entry(folder.parent).or_default().push(leaf);
    }
    by_parent
}
