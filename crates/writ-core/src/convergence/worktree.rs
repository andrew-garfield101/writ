//! Sprint 12 item 2, slice 1: fold one git worktree's sealed work onto main.
//!
//! The fold runs at `writ finish` in the main checkout. Per worktree:
//! base = the merge base of main's HEAD and the commit recorded on the
//! worktree's last seal ([`fold_base_commit`]); left = what main would
//! commit for a path; right = the worktree specs' last sealed version of
//! that path. Only paths the worktree sealed take part, so a worktree on a
//! stale base never reverts main's later work on files it did not touch.
//!
//! Finish never picks a side: a path that does not merge cleanly, or a
//! merge that would drop a line a side sealed, skips the whole worktree
//! with one line naming the paths ([`Skip::line`]). So do unsealed changes
//! in the worktree, an unreadable base, and a live claim on the worktree's
//! specs ([`skip_before_fold`]). A fold that would change nothing is
//! [`FoldOutcome::Unchanged`], so finish can run twice.
//!
//! This module works on plain inputs; the repository glue gathers them.

use std::collections::{BTreeMap, HashMap};

use super::survival::{merge_losses_informed, SurvivalLoss};
use super::{three_way_merge, FileMergeResult};

/// One path in a fold: its content at the base commit, on main, and as the
/// worktree sealed it. `None` is "absent" (not in the tree, or deleted).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldPath {
    pub base: Option<String>,
    pub left: Option<String>,
    pub right: Option<String>,
}

/// Everything one fold needs, for one worktree.
#[derive(Debug, Clone, Default)]
pub struct FoldInput {
    /// The worktree, as its skip line names it (git's worktree id).
    pub worktree: String,
    /// Main's HEAD seal and the worktree's newest seal, for the skip line.
    pub left_seal: Option<String>,
    pub right_seal: Option<String>,
    /// The paths the worktree's specs sealed.
    pub paths: BTreeMap<String, FoldPath>,
    /// Survival sides per path: (spec id or "main", that side's version).
    /// Each side's additions relative to the base must be in the result.
    pub sides: BTreeMap<String, Vec<(String, String)>>,
    /// Per path, per spec: lines a seal removed while its recorded base
    /// held them (never a converge seal), which the merge may drop.
    pub excused: BTreeMap<String, HashMap<String, HashMap<String, usize>>>,
}

/// Why a worktree was not folded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// The worktree and main changed the same lines: per path, the base
    /// line ranges (1-based, inclusive) of the conflicting regions.
    Conflict {
        regions: Vec<(String, usize, usize)>,
    },
    /// The clean merge would drop lines a side sealed.
    WouldLoseLines,
    /// The worktree holds changes no seal recorded.
    Unsealed,
    /// The worktree's recorded path exists but is no longer a git worktree
    /// of this repository (moved, or replaced by another checkout), so its
    /// files cannot be trusted for the unsealed check. A missing path is a
    /// note, not a skip ([`WorktreeFoldPlan::path_gone`]).
    NotThisWorktree { path: String },
    /// The base commit cannot be read (the commit on the worktree's last
    /// seal is gone from git, or there is no git).
    NoBase,
    /// A spec of the worktree is claimed by a live holder (finding 275's
    /// rule: its recorded pid is running).
    LiveClaim { spec: String, holder: String },
}

/// A worktree left out of this finish, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skip {
    pub worktree: String,
    pub reason: SkipReason,
    /// The paths the reason is about.
    pub paths: Vec<String>,
    /// For [`SkipReason::WouldLoseLines`]: what would be lost.
    pub losses: Vec<SurvivalLoss>,
    /// Main's HEAD seal and the worktree's newest seal (conflict line).
    pub left_seal: Option<String>,
    pub right_seal: Option<String>,
    /// The worktree's directory as the user sees it from the main checkout
    /// (`../wt-x`, `.claude/worktrees/cc`), when known.
    pub dir: Option<String>,
}

/// "line 5" or "lines 5 to 7".
fn lines_label(a: usize, b: usize) -> String {
    if a == b {
        format!("line {a}")
    } else {
        format!("lines {a} to {b}")
    }
}

fn short12(id: &str) -> &str {
    &id[..12.min(id.len())]
}

impl Skip {
    /// "worktree <id> (<dir>)".
    pub fn label(&self) -> String {
        match &self.dir {
            Some(d) => format!("worktree {} ({d})", self.worktree),
            None => format!("worktree {}", self.worktree),
        }
    }

    /// The one line finish prints for this worktree (wording agreed with the
    /// CLI assertions' owner; rulings of 2026-12-28 on the 0.4.8 fold review).
    pub fn line(&self) -> String {
        let who = self.label();
        let id = &self.worktree;
        let paths = self.paths.join(", ");
        let at_dir = self.dir.as_deref().unwrap_or(id.as_str());
        match &self.reason {
            SkipReason::Conflict { regions } => {
                let main = match &self.left_seal {
                    Some(s) => format!("main (seal {})", short12(s)),
                    None => "main".to_string(),
                };
                let here = match &self.right_seal {
                    Some(s) => format!("{id} (seal {})", short12(s)),
                    None => id.to_string(),
                };
                let at: Vec<String> = regions
                    .iter()
                    .map(|(p, a, b)| format!("{p} {}", lines_label(*a, *b)))
                    .collect();
                format!(
                    "{who} not converged: changed in {main} and in {here}: {}; in {at_dir}, take main's {} into your copy and seal it, then finish again",
                    at.join(", "),
                    at.join(" and ")
                )
            }
            SkipReason::WouldLoseLines => {
                let n: usize = self.losses.iter().map(|l| l.lines.len()).sum();
                format!(
                    "{who} not converged: merging it would drop {n} sealed line(s) in {paths}; nothing was written"
                )
            }
            SkipReason::Unsealed => {
                format!("{who} has unsealed changes: {paths}; seal them, then finish again")
            }
            SkipReason::NotThisWorktree { path } => format!(
                "{who} not converged: its path {path} is no longer a git worktree of this checkout; seal its work there, then finish again"
            ),
            SkipReason::NoBase => format!(
                "{who} not converged: the commit its last seal recorded is no longer in git, so there is no base to merge from"
            ),
            SkipReason::LiveClaim { spec, holder } => format!(
                "{who} is live: spec '{spec}' is claimed by '{holder}', which is still running; finish again after it stops"
            ),
        }
    }

    /// The reason in a few words, for the receipt's "Not converged" entry
    /// and finish's left out list.
    pub fn word(&self) -> &'static str {
        match self.reason {
            SkipReason::Conflict { .. } => "conflict",
            SkipReason::WouldLoseLines => "would lose lines",
            SkipReason::Unsealed => "unsealed changes",
            SkipReason::NotThisWorktree { .. } => "not a worktree of this checkout",
            SkipReason::NoBase => "no base",
            SkipReason::LiveClaim { .. } => "live claim",
        }
    }
}

/// The result of folding one worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FoldOutcome {
    /// Main already holds every path as the fold would leave it.
    Unchanged,
    /// The paths whose content changes, with the folded content (`None`:
    /// the path is deleted).
    Folded {
        files: BTreeMap<String, Option<String>>,
    },
    Skipped(Skip),
}

/// What the repository glue knows about a worktree before any merge.
#[derive(Debug, Clone, Copy, Default)]
pub struct PreFold<'a> {
    /// The recorded path when it exists but is no longer a git worktree of
    /// this repository.
    pub not_this_worktree: Option<&'a str>,
    /// `(spec, holder)` when a spec of the worktree is claimed by a live
    /// holder.
    pub live_claim: Option<(&'a str, &'a str)>,
    /// Paths in the worktree with changes no seal recorded.
    pub unsealed: &'a [String],
    /// The base commit can be read.
    pub base_readable: bool,
}

/// The skip reasons known before any merge (A9, A11), first match wins:
/// not a worktree of this repository, a live claim, unsealed changes, no
/// base. `None`: go ahead.
pub fn skip_before_fold(worktree: &str, facts: PreFold<'_>) -> Option<Skip> {
    let skip = |reason, paths: Vec<String>| Skip {
        worktree: worktree.to_string(),
        reason,
        paths,
        losses: Vec::new(),
        left_seal: None,
        right_seal: None,
        dir: None,
    };
    if let Some(path) = facts.not_this_worktree {
        return Some(skip(
            SkipReason::NotThisWorktree {
                path: path.to_string(),
            },
            Vec::new(),
        ));
    }
    if let Some((spec, holder)) = facts.live_claim {
        return Some(skip(
            SkipReason::LiveClaim {
                spec: spec.to_string(),
                holder: holder.to_string(),
            },
            Vec::new(),
        ));
    }
    if !facts.unsealed.is_empty() {
        let mut p = facts.unsealed.to_vec();
        p.sort();
        return Some(skip(SkipReason::Unsealed, p));
    }
    if !facts.base_readable {
        return Some(skip(SkipReason::NoBase, Vec::new()));
    }
    None
}

/// One path's merge: `Ok(Some(c))` the folded content (`None` inside:
/// deleted), `Err(ranges)` a conflict with its base line ranges.
fn merge_path(p: &FoldPath) -> Result<Option<String>, Vec<(usize, usize)>> {
    let FoldPath { base, left, right } = p;
    if right == left || right == base {
        return Ok(left.clone());
    }
    if left == base {
        return Ok(right.clone());
    }
    let whole = || {
        let n = base.as_deref().map_or(0, |b| b.lines().count());
        vec![(1, n.max(1))]
    };
    // Both sides changed the path, differently.
    match (base, left, right) {
        // One side deleted the file, the other changed it.
        (Some(_), None, Some(_)) | (Some(_), Some(_), None) => Err(whole()),
        (b, Some(l), Some(r)) => match three_way_merge(b.as_deref().unwrap_or(""), l, r) {
            FileMergeResult::Clean(m) => Ok(Some(m)),
            FileMergeResult::Conflict(regions) => Err(regions
                .iter()
                .map(|r| {
                    let a = r.base_start.max(1);
                    (a, a + r.base_lines.len().max(1) - 1)
                })
                .collect()),
        },
        // Both absent cannot differ; base absent and one side absent was
        // handled by `left == base` or `right == base`.
        _ => Err(whole()),
    }
}

/// Fold one worktree (slice 1: no region resolution, no escalation).
pub fn fold_worktree(input: &FoldInput) -> FoldOutcome {
    let mut files = BTreeMap::new();
    let mut conflicts = Vec::new();
    for (path, p) in &input.paths {
        match merge_path(p) {
            Ok(m) => {
                if m != p.left {
                    files.insert(path.clone(), m);
                }
            }
            Err(ranges) => conflicts.push((path.clone(), ranges)),
        }
    }
    if !conflicts.is_empty() {
        return FoldOutcome::Skipped(Skip {
            worktree: input.worktree.clone(),
            paths: conflicts.iter().map(|(p, _)| p.clone()).collect(),
            reason: SkipReason::Conflict {
                regions: conflicts
                    .iter()
                    .flat_map(|(p, rs)| rs.iter().map(move |(a, b)| (p.clone(), *a, *b)))
                    .collect(),
            },
            losses: Vec::new(),
            left_seal: input.left_seal.clone(),
            right_seal: input.right_seal.clone(),
            dir: None,
        });
    }
    // Survival of the fold: every side's additions over the base are in the
    // result (a converge seal is never evidence that a line was meant to
    // go, so only the caller's excused removals may be missing).
    let mut losses = Vec::new();
    for (path, p) in &input.paths {
        let merged = match files.get(path) {
            Some(m) => m.clone(),
            None => p.left.clone(),
        };
        let Some(sides) = input.sides.get(path) else {
            continue;
        };
        let none = HashMap::new();
        losses.extend(merge_losses_informed(
            path,
            p.base.as_deref().unwrap_or(""),
            sides,
            input.excused.get(path).unwrap_or(&none),
            merged.as_deref().unwrap_or(""),
            &[],
        ));
    }
    if !losses.is_empty() {
        let mut paths: Vec<String> = losses.iter().map(|l| l.path.clone()).collect();
        paths.sort();
        paths.dedup();
        return FoldOutcome::Skipped(Skip {
            worktree: input.worktree.clone(),
            reason: SkipReason::WouldLoseLines,
            paths,
            losses,
            left_seal: input.left_seal.clone(),
            right_seal: input.right_seal.clone(),
            dir: None,
        });
    }
    if files.is_empty() {
        FoldOutcome::Unchanged
    } else {
        FoldOutcome::Folded { files }
    }
}

/// The fold's base commit (A5): the merge base of main's HEAD and the
/// commit recorded on the worktree's last seal, as a full sha. `None` when
/// either commit is not in git or they share no history.
#[cfg(feature = "bridge")]
pub fn fold_base_commit(
    git_dir_or_workdir: &std::path::Path,
    main_head: &str,
    worktree_head: &str,
) -> Option<String> {
    let g = git2::Repository::discover(git_dir_or_workdir).ok()?;
    let a = git2::Oid::from_str(main_head).ok()?;
    let b = git2::Oid::from_str(worktree_head).ok()?;
    g.find_commit(a).ok()?;
    g.find_commit(b).ok()?;
    g.merge_base(a, b).ok().map(|o| o.to_string())
}

/// The content of `path` at `commit`, `Ok(None)` when the commit's tree
/// lacks it; `Err` when the commit cannot be read.
#[cfg(feature = "bridge")]
pub fn content_at_commit(
    git_dir_or_workdir: &std::path::Path,
    commit: &str,
    path: &str,
) -> Result<Option<String>, ()> {
    let g = git2::Repository::discover(git_dir_or_workdir).map_err(|_| ())?;
    let c = g
        .find_commit(git2::Oid::from_str(commit).map_err(|_| ())?)
        .map_err(|_| ())?;
    let tree = c.tree().map_err(|_| ())?;
    let Ok(entry) = tree.get_path(std::path::Path::new(path)) else {
        return Ok(None);
    };
    let blob = g.find_blob(entry.id()).map_err(|_| ())?;
    Ok(Some(String::from_utf8_lossy(blob.content()).into_owned()))
}

// ── Repository glue: gather one worktree's fold inputs from the store ──

/// The plan for one git worktree workspace at finish: what the fold would
/// do, and the facts a converge seal records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeFoldPlan {
    /// The workspace (`wt-<git worktree id>`).
    pub workspace: String,
    /// Git's worktree id, from the seals' `origin` (or the workspace name).
    pub worktree: String,
    pub branch: Option<String>,
    /// The done, uncommitted specs whose seals were made there.
    pub specs: Vec<String>,
    /// The newest seal of those specs (the right side's tip).
    pub right_seal: Option<String>,
    /// Main's HEAD seal at planning time.
    pub left_seal: Option<String>,
    /// The merge base used, when it could be read.
    pub base_commit: Option<String>,
    /// The worktree's recorded path is gone (removed): the fold runs from
    /// the store.
    pub path_gone: bool,
    /// The worktree's directory relative to the main checkout.
    pub dir: String,
    pub outcome: FoldOutcome,
}

impl WorktreeFoldPlan {
    /// "worktree <id> (<dir>)".
    pub fn label(&self) -> String {
        format!("worktree {} ({})", self.worktree, self.dir)
    }
}

/// `path` relative to `from` for display: `../wt-x`, `.claude/worktrees/cc`,
/// or `path` itself when they share no ancestor.
pub fn display_relative(from: &std::path::Path, path: &std::path::Path) -> String {
    // A removed worktree's path no longer exists: canonicalize its nearest
    // existing ancestor and keep the rest, so /var and /private/var agree.
    let canon = |p: &std::path::Path| {
        let mut base = p.to_path_buf();
        let mut rest: Vec<std::ffi::OsString> = Vec::new();
        loop {
            if let Ok(c) = base.canonicalize() {
                return rest.iter().rev().fold(c, |acc, r| acc.join(r));
            }
            match (base.parent(), base.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_os_string());
                    base = parent.to_path_buf();
                }
                _ => return p.to_path_buf(),
            }
        }
    };
    let (from, path) = (canon(from), canon(path));
    let a: Vec<_> = from.components().collect();
    let b: Vec<_> = path.components().collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if common == 0 {
        return path.display().to_string();
    }
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_string(), a.len() - common).collect();
    parts.extend(
        b[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

/// A converge seal written by a finish whose commit has not happened yet
/// (finding 299: the commit can fail after the fold).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingConverged {
    pub worktree: String,
    pub dir: String,
    #[serde(default)]
    pub branch: Option<String>,
    pub seal: String,
    pub right_seal: String,
    pub files: Vec<String>,
    #[serde(default)]
    pub gone: bool,
}

impl PendingConverged {
    /// (worktree id, directory).
    pub fn id_dir(&self) -> (String, String) {
        (self.worktree.clone(), self.dir.clone())
    }
}

/// `.writ/workspaces/<ws>/converged.json`: converge seals not yet in a
/// commit.
pub const PENDING_RECORD: &str = "converged.json";

fn pending_path(repo: &crate::Repository, workspace: &str) -> std::path::PathBuf {
    repo.writ_dir()
        .join("workspaces")
        .join(workspace)
        .join(PENDING_RECORD)
}

/// The converge seals of `workspace` no commit has carried yet.
pub fn pending_converged(repo: &crate::Repository, workspace: &str) -> Vec<PendingConverged> {
    std::fs::read(pending_path(repo, workspace))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Forget the pending converge seals of `workspace` (a commit carried them).
pub fn clear_pending_converged(repo: &crate::Repository, workspace: &str) {
    let _ = std::fs::remove_file(pending_path(repo, workspace));
}

fn add_pending_converged(
    repo: &crate::Repository,
    workspace: &str,
    p: PendingConverged,
) -> crate::error::WritResult<()> {
    let mut all = pending_converged(repo, workspace);
    all.push(p);
    let b = serde_json::to_vec_pretty(&all)?;
    crate::fsutil::atomic_write(&pending_path(repo, workspace), &b)
}

/// The newest seal on main's chain that changed any of `paths`, never a
/// converge seal (finding 299: the conflict line names main's own edit).
pub fn main_seal_changing(repo: &crate::Repository, paths: &[String]) -> Option<String> {
    let head = std::fs::read_to_string(repo.writ_dir().join("workspaces/main/HEAD")).ok()?;
    let mut current = Some(head.trim().to_string()).filter(|s| !s.is_empty());
    let mut walked = 0;
    while let Some(id) = current {
        walked += 1;
        if walked > 5000 {
            return None;
        }
        let seal = repo.load_seal(&id).ok()?;
        if seal.converged_from.is_none() && seal.changes.iter().any(|c| paths.contains(&c.path)) {
            return Some(seal.id);
        }
        current = seal.parent.clone();
    }
    None
}

/// Finding 305: the lines each fold spec's side may lack because another
/// fold spec's seal removed them while its recorded base held them (the
/// informed removal rule survival uses, [`super::survival::informed_removals`]).
/// `changes`: each fold seal's (spec, recorded old version, sealed version)
/// of one path, in seal order; `specs`: the fold specs with a side on it.
pub fn excused_by_seals(
    changes: &[(String, String, String)],
    specs: &[String],
) -> HashMap<String, HashMap<String, usize>> {
    let mut out: HashMap<String, HashMap<String, usize>> = HashMap::new();
    for (by, old, new) in changes {
        let removed = super::survival::informed_removals(old, new);
        for spec in specs.iter().filter(|s| *s != by) {
            let e = out.entry(spec.clone()).or_default();
            for (line, n) in &removed {
                *e.entry((*line).to_string()).or_default() += n;
            }
        }
    }
    out
}

/// Workspaces of the store that are git worktrees, sorted.
pub fn git_worktree_workspaces(repo: &crate::Repository) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(repo.writ_dir().join("workspaces")) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            crate::workspace::WorkspaceConfig::load(repo.writ_dir(), n)
                .is_some_and(|c| c.is_git_worktree())
        })
        .collect();
    out.sort();
    out
}

/// Every seal of `spec` made in `workspace`, oldest first.
#[cfg(feature = "bridge")]
fn seals_in(
    repo: &crate::Repository,
    spec: &str,
    workspace: &str,
) -> crate::error::WritResult<Vec<crate::seal::Seal>> {
    let mut v: Vec<crate::seal::Seal> = repo
        .spec_seals(spec)?
        .into_iter()
        .filter(|s| s.workspace == workspace)
        .collect();
    v.sort_by_key(|s| s.timestamp);
    Ok(v)
}

#[cfg(feature = "bridge")]
fn text(repo: &crate::Repository, hash: Option<&str>) -> crate::error::WritResult<Option<String>> {
    match hash {
        None => Ok(None),
        Some(h) => Ok(Some(
            String::from_utf8_lossy(&repo.object_content(h)?).into_owned(),
        )),
    }
}

/// Plan the fold of git worktree workspace `workspace` into main, for a
/// repository opened in the main checkout. `None` when the worktree has no
/// done, uncommitted spec (nothing to fold).
#[cfg(feature = "bridge")]
pub fn plan_worktree_fold(
    repo: &crate::Repository,
    workspace: &str,
) -> crate::error::WritResult<Option<WorktreeFoldPlan>> {
    plan_worktree_fold_over(repo, workspace, &BTreeMap::new())
}

/// The content main holds for some paths that the store does not show yet:
/// what earlier folds of a dry run would have written (finding 303). A
/// path's entry is its content, `None` when the fold deletes it.
pub type Overlay = BTreeMap<String, Option<String>>;

/// [`plan_worktree_fold`] with `overlay` taken as main's content where it
/// has an entry, so a dry run plans each worktree against main as the
/// worktrees folded before it would leave it (finding 303).
#[cfg(feature = "bridge")]
pub fn plan_worktree_fold_over(
    repo: &crate::Repository,
    workspace: &str,
    overlay: &Overlay,
) -> crate::error::WritResult<Option<WorktreeFoldPlan>> {
    let Some(cfg) = crate::workspace::WorkspaceConfig::load(repo.writ_dir(), workspace) else {
        return Ok(None);
    };
    let specs = repo.list_specs()?;
    // Specs with a seal made in this workspace.
    let mut here: Vec<&crate::spec::Spec> = Vec::new();
    for s in &specs {
        if s.workspace.as_deref() == Some(workspace)
            || !seals_in(repo, &s.id, workspace)?.is_empty()
        {
            here.push(s);
        }
    }
    let fold: Vec<&crate::spec::Spec> = here
        .iter()
        .copied()
        .filter(|s| s.is_committable() && !s.sealed_by.is_empty())
        .collect();
    if fold.is_empty() {
        return Ok(None);
    }
    let mut fold_seals: Vec<crate::seal::Seal> = Vec::new();
    for s in &fold {
        fold_seals.extend(seals_in(repo, &s.id, workspace)?);
    }
    fold_seals.sort_by_key(|s| s.timestamp);
    let last = fold_seals.last().cloned();
    let origin = last.as_ref().and_then(|s| s.origin.clone());
    let mut plan = WorktreeFoldPlan {
        workspace: workspace.to_string(),
        worktree: origin
            .as_ref()
            .map(|o| o.worktree.clone())
            .unwrap_or_else(|| workspace.to_string()),
        branch: origin
            .as_ref()
            .and_then(|o| o.branch.clone())
            .or_else(|| cfg.branch.clone()),
        specs: fold.iter().map(|s| s.id.clone()).collect(),
        right_seal: last.as_ref().map(|s| s.id.clone()),
        left_seal: std::fs::read_to_string(repo.writ_dir().join("workspaces/main/HEAD"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        base_commit: None,
        path_gone: false,
        dir: display_relative(repo.root(), std::path::Path::new(&cfg.path)),
        outcome: FoldOutcome::Unchanged,
    };

    // Facts before any merge.
    let wt_root = std::path::PathBuf::from(&cfg.path);
    let same_main = |w: &crate::locate::WorktreeInfo| {
        let a = w.main_root.canonicalize().ok();
        let b = repo.root().canonicalize().ok();
        a.is_some() && a == b
    };
    // Ruling (CC): a missing path is a note and the fold runs from the
    // store; a path that exists but is no longer a worktree of this
    // repository is a skip, since its files cannot be trusted.
    plan.path_gone = !wt_root.exists();
    let not_this =
        !plan.path_gone && !crate::locate::worktree_at(&wt_root).is_some_and(|w| same_main(&w));
    let mut live: Option<(String, String)> = None;
    // A live claim is an open spec there whose holder is running (finding
    // 275's rule). A done spec's claim says nothing: the holder (often the
    // whole Claude Code session) outlives the work it finished.
    for s in here
        .iter()
        .filter(|s| s.status != crate::spec::SpecStatus::Complete)
    {
        let Some(holder) = s.claimed_by.as_deref() else {
            continue;
        };
        if matches!(
            crate::doctor::stale_verdict_here(repo.writ_dir(), s),
            crate::doctor::StaleVerdict::Alive(_)
        ) {
            live = Some((s.id.clone(), holder.to_string()));
            break;
        }
    }
    // Unsealed changes: the worktree's own working state, as `writ status`
    // there sees it.
    let unsealed: Vec<String> = if plan.path_gone || not_this {
        Vec::new()
    } else {
        crate::Repository::discover(&wt_root)?
            .state()?
            .changes
            .into_iter()
            .map(|c| c.path)
            .collect()
    };
    let main_head = git2::Repository::discover(repo.root()).ok().and_then(|g| {
        g.head()
            .ok()?
            .peel_to_commit()
            .ok()
            .map(|c| c.id().to_string())
    });
    let base = match (&main_head, origin.as_ref().map(|o| o.head_commit.as_str())) {
        (Some(m), Some(h)) if !h.is_empty() => fold_base_commit(repo.root(), m, h),
        _ => None,
    };
    plan.base_commit = base.clone();
    let facts = PreFold {
        not_this_worktree: not_this.then_some(cfg.path.as_str()),
        live_claim: live.as_ref().map(|(s, h)| (s.as_str(), h.as_str())),
        unsealed: &unsealed,
        base_readable: base.is_some(),
    };
    if let Some(skip) = skip_before_fold(&plan.worktree, facts) {
        let mut skip = skip;
        skip.dir = Some(plan.dir.clone());
        plan.outcome = FoldOutcome::Skipped(skip);
        return Ok(Some(plan));
    }
    let base = base.expect("checked by skip_before_fold");
    let main_head = main_head.expect("a base implies main's HEAD");

    // Right: each path's version at the newest fold seal that recorded it;
    // sides: each fold spec's own last version of the path.
    let mut right: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut spec_sides: BTreeMap<String, BTreeMap<String, Option<String>>> = BTreeMap::new();
    for seal in &fold_seals {
        for c in &seal.changes {
            right.insert(c.path.clone(), c.new_hash.clone());
            if let Some(sp) = &seal.spec_id {
                spec_sides
                    .entry(c.path.clone())
                    .or_default()
                    .insert(sp.clone(), c.new_hash.clone());
            }
        }
    }
    // Left: the tree finish would commit for main's own done specs, git HEAD
    // elsewhere.
    let in_worktrees: std::collections::HashSet<String> =
        git_worktree_workspaces(repo).into_iter().collect();
    let mut main_done: Vec<String> = Vec::new();
    for s in specs.iter().filter(|s| s.is_committable()) {
        let any_wt = repo
            .spec_seals(&s.id)?
            .iter()
            .any(|x| in_worktrees.contains(&x.workspace));
        if !any_wt {
            main_done.push(s.id.clone());
        }
    }
    let staged = if main_done.is_empty() {
        HashMap::new()
    } else {
        super::survival::finish_tree(repo, &main_done)?.0
    };
    let main_index =
        crate::index::Index::load(&repo.writ_dir().join("workspaces/main/index.json"))?;
    let mut input = FoldInput {
        worktree: plan.worktree.clone(),
        left_seal: plan.left_seal.clone(),
        right_seal: plan.right_seal.clone(),
        ..Default::default()
    };
    for (path, r) in &right {
        let b = content_at_commit(repo.root(), &base, path).map_err(|()| {
            crate::error::WritError::Other(format!("cannot read {path} at {base}"))
        })?;
        // Left: what finish would commit for main's own done specs, else
        // main's sealed state (its index, which a converge seal updates, so
        // folding again changes nothing: A10), else git HEAD.
        let left = match (staged.get(path), main_index.get_hash(path)) {
            _ if overlay.contains_key(path) => overlay[path].clone(),
            (Some(c), _) => c.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()),
            (None, Some(h)) => text(repo, Some(h))?,
            (None, None) => content_at_commit(repo.root(), &main_head, path).map_err(|()| {
                crate::error::WritError::Other(format!("cannot read {path} at {main_head}"))
            })?,
        };
        let r = text(repo, r.as_deref())?;
        let mut sides: Vec<(String, String)> = Vec::new();
        if let Some(l) = &left {
            sides.push(("main".to_string(), l.clone()));
        }
        for (sp, h) in spec_sides.get(path).into_iter().flatten() {
            if let Some(t) = text(repo, h.as_deref())? {
                sides.push((sp.clone(), t));
            }
        }
        input.sides.insert(path.clone(), sides);
        // Finding 305: a fold seal that removed a line its recorded base held
        // removed it on purpose; another fold spec's side may lack it.
        let mut changes: Vec<(String, String, String)> = Vec::new();
        for seal in &fold_seals {
            let Some(sp) = &seal.spec_id else { continue };
            for c in seal.changes.iter().filter(|c| &c.path == path) {
                let old = text(repo, c.old_hash.as_deref())?.unwrap_or_default();
                let new = text(repo, c.new_hash.as_deref())?.unwrap_or_default();
                changes.push((sp.clone(), old, new));
            }
        }
        let specs_here: Vec<String> = spec_sides
            .get(path)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        input
            .excused
            .insert(path.clone(), excused_by_seals(&changes, &specs_here));
        input.paths.insert(
            path.clone(),
            FoldPath {
                base: b,
                left,
                right: r,
            },
        );
    }
    plan.outcome = fold_worktree(&input);
    if let FoldOutcome::Skipped(skip) = &mut plan.outcome {
        skip.dir = Some(plan.dir.clone());
        if matches!(skip.reason, SkipReason::Conflict { .. }) {
            skip.left_seal = main_seal_changing(repo, &skip.paths);
        }
    }
    Ok(Some(plan))
}

/// Apply a planned fold in the main checkout: write the folded files and
/// record one converge seal (no spec, agent `convergence`, parent = main's
/// HEAD) whose signed `converged_from` names the inputs. `Ok(None)` when the
/// plan folds nothing (unchanged or skipped). `repo` must be open on main.
pub fn apply_worktree_fold(
    repo: &mut crate::Repository,
    plan: &WorktreeFoldPlan,
) -> crate::error::WritResult<Option<crate::seal::Seal>> {
    let FoldOutcome::Folded { files } = &plan.outcome else {
        return Ok(None);
    };
    if repo.active_workspace() != "main" {
        return Err(crate::error::WritError::Other(format!(
            "a worktree fold runs in the main checkout, not workspace '{}'",
            repo.active_workspace()
        )));
    }
    let (Some(base), Some(right)) = (&plan.base_commit, &plan.right_seal) else {
        return Err(crate::error::WritError::Other(
            "a folded plan records its base commit and right seal".into(),
        ));
    };
    for (path, content) in files {
        let abs = repo.root().join(path);
        crate::own_writes::note(repo.writ_dir(), path);
        match content {
            Some(c) => {
                if let Some(parent) = abs.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&abs, c)?;
            }
            None => {
                if abs.exists() {
                    std::fs::remove_file(&abs)?;
                }
            }
        }
    }
    repo.set_converged_from(Some(crate::seal::ConvergedFrom {
        worktree: plan.worktree.clone(),
        branch: plan.branch.clone(),
        base_commit: base.clone(),
        right_seal: right.clone(),
        left_seal: plan.left_seal.clone(),
        resolutions: Vec::new(),
    }));
    let paths: Vec<String> = files.keys().cloned().collect();
    let sealed = repo.seal_paths(
        crate::seal::AgentIdentity {
            id: "convergence".to_string(),
            agent_type: crate::seal::AgentType::Agent,
        },
        format!(
            "converge worktree {} ({} file(s)) from {}",
            plan.worktree,
            paths.len(),
            &right[..12.min(right.len())]
        ),
        None,
        crate::seal::TaskStatus::Complete,
        crate::seal::Verification::default(),
        &paths,
        false,
    );
    repo.set_converged_from(None);
    let sealed = sealed?;
    add_pending_converged(
        repo,
        &plan.workspace,
        PendingConverged {
            worktree: plan.worktree.clone(),
            dir: plan.dir.clone(),
            branch: plan.branch.clone(),
            seal: sealed.id.clone(),
            right_seal: right.clone(),
            files: paths.clone(),
            gone: plan.path_gone,
        },
    )?;
    Ok(Some(sealed))
}

/// Sprint 12 item 2 slice 2 (3): the order finish folds worktrees in, by
/// [`super::compute_merge_order`]: the worktree whose sealed paths overlap
/// least with what is already folded first, then the one with more seals,
/// then the workspace name. For edits at different lines the result does
/// not depend on the order (three way merges of disjoint hunks commute);
/// when two worktrees change the same lines, the order decides which one
/// is skipped, and this makes that choice the same whatever the worktrees
/// are named or when they were made, unless they tie on overlap and seals.
pub fn fold_order(repo: &crate::Repository) -> crate::error::WritResult<Vec<String>> {
    let wss = git_worktree_workspaces(repo);
    let specs = repo.list_specs()?;
    let mut candidates = Vec::new();
    for ws in &wss {
        let mut files = std::collections::HashSet::new();
        let mut seals = 0usize;
        for s in specs.iter().filter(|s| s.is_committable()) {
            for seal in repo
                .spec_seals(&s.id)?
                .into_iter()
                .filter(|x| &x.workspace == ws)
            {
                seals += 1;
                files.extend(seal.changes.into_iter().map(|c| c.path));
            }
        }
        candidates.push(super::MergeCandidate {
            spec_id: ws.clone(),
            modified_files: files,
            seal_count: seals,
        });
    }
    Ok(super::compute_merge_order(
        &candidates,
        &std::collections::HashSet::new(),
    ))
}

/// `.writ/workspaces/<ws>/skipped.json`: the last finish that skipped this
/// worktree, so the skip is not forgotten (ruling, CC 2026-12-27).
pub const SKIP_RECORD: &str = "skipped.json";

/// Record `skip` for `workspace` under main's store, or clear the record
/// when the worktree folded (`None`). Advisory: a failed write is ignored.
pub fn record_skip(repo: &crate::Repository, workspace: &str, skip: Option<&Skip>) {
    let path = repo
        .writ_dir()
        .join("workspaces")
        .join(workspace)
        .join(SKIP_RECORD);
    match skip {
        None => {
            let _ = std::fs::remove_file(&path);
        }
        Some(s) => {
            let rec = serde_json::json!({
                "skipped_at": chrono::Utc::now().to_rfc3339(),
                "worktree": s.worktree,
                "reason": s.word(),
                "line": s.line(),
                "paths": s.paths,
            });
            if let Ok(b) = serde_json::to_vec_pretty(&rec) {
                let _ = crate::fsutil::write_advisory(&path, &b);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> Option<String> {
        Some(t.to_string())
    }

    fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    fn input(paths: Vec<(&str, FoldPath)>) -> FoldInput {
        let mut sides = BTreeMap::new();
        let mut map = BTreeMap::new();
        for (path, p) in paths {
            let mut v = Vec::new();
            if let Some(l) = &p.left {
                v.push(("main".to_string(), l.clone()));
            }
            if let Some(r) = &p.right {
                v.push(("wt-spec".to_string(), r.clone()));
            }
            sides.insert(path.to_string(), v);
            map.insert(path.to_string(), p);
        }
        FoldInput {
            worktree: "wt-a".into(),
            left_seal: Some("1111111111112222".into()),
            right_seal: Some("aaaaaaaaaaaabbbb".into()),
            paths: map,
            sides,
            excused: BTreeMap::new(),
        }
    }

    /// A1: worktree and main edit different lines of one file.
    #[test]
    fn a1_different_lines_of_one_file_fold_clean_and_hold_both() {
        let base = lines(10);
        let left = base.replace("line 2\n", "main edit\n");
        let right = base.replace("line 8\n", "worktree edit\n");
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&left),
                right: s(&right),
            },
        )]));
        let FoldOutcome::Folded { files } = out else {
            panic!("A1: clean fold expected, got {out:?}");
        };
        let m = files["f.txt"].as_deref().unwrap();
        assert!(
            m.contains("main edit\n") && m.contains("worktree edit\n"),
            "{m}"
        );
        assert!(!m.contains("line 2\n") && !m.contains("line 8\n"), "{m}");
    }

    /// A2: both edit the same lines: the worktree is skipped whole and the
    /// line names the path.
    #[test]
    fn a2_same_lines_skip_the_whole_worktree_naming_the_path() {
        let base = lines(5);
        let other = "other.txt";
        let out = fold_worktree(&input(vec![
            (
                "f.txt",
                FoldPath {
                    base: s(&base),
                    left: s(&base.replace("line 3\n", "main\n")),
                    right: s(&base.replace("line 3\n", "worktree\n")),
                },
            ),
            (
                other,
                FoldPath {
                    base: None,
                    left: None,
                    right: s("new\n"),
                },
            ),
        ]));
        let FoldOutcome::Skipped(skip) = out else {
            panic!("A2: skip expected, got {out:?}");
        };
        assert_eq!(
            skip.reason,
            SkipReason::Conflict {
                regions: vec![("f.txt".into(), 3, 3)]
            }
        );
        assert_eq!(skip.paths, vec!["f.txt".to_string()]);
        let line = skip.line();
        assert_eq!(
            line,
            "worktree wt-a not converged: changed in main (seal 111111111111) and in wt-a (seal aaaaaaaaaaaa): f.txt line 3; in wt-a, take main's f.txt line 3 into your copy and seal it, then finish again"
        );
        assert!(!line.contains(other), "{line}");
    }

    /// A3: forked from a stale base; main added lines to the same file after
    /// the fork. Every main line is kept and the worktree's lines are added.
    #[test]
    fn a3_stale_base_keeps_every_line_main_added_after_the_fork() {
        let base = lines(10);
        let left = base
            .replace("line 1\n", "line 1\nmain after fork a\n")
            .replace("line 5\n", "line 5\nmain after fork b\n");
        let right = base.replace("line 9\n", "line 9\nworktree line\n");
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&left),
                right: s(&right),
            },
        )]));
        let FoldOutcome::Folded { files } = out else {
            panic!("A3: clean fold expected, got {out:?}");
        };
        let m = files["f.txt"].as_deref().unwrap();
        for l in ["main after fork a", "main after fork b", "worktree line"] {
            assert!(m.contains(l), "A3: {l} kept: {m}");
        }
    }

    /// A4: only the paths given take part; a path the worktree sealed as it
    /// already is on main changes nothing.
    #[test]
    fn a4_a_path_main_holds_already_is_not_changed() {
        let out = fold_worktree(&input(vec![(
            "same.txt",
            FoldPath {
                base: s("a\n"),
                left: s("a\nb\n"),
                right: s("a\n"),
            },
        )]));
        assert_eq!(out, FoldOutcome::Unchanged, "A4: main's version stays");
    }

    /// A10: a second fold of the same worktree, with main now holding the
    /// result, is a no op.
    #[test]
    fn a10_folding_again_after_main_holds_the_result_is_unchanged() {
        let base = lines(6);
        let left = base.replace("line 1\n", "main\n");
        let right = base.replace("line 6\n", "wt\n");
        let first = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&left),
                right: s(&right),
            },
        )]));
        let FoldOutcome::Folded { files } = first else {
            panic!("{first:?}");
        };
        let now = files["f.txt"].clone();
        let again = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: now,
                right: s(&right),
            },
        )]));
        assert_eq!(again, FoldOutcome::Unchanged);
    }

    /// A deletion on one side and an edit on the other is a conflict, never
    /// a silent pick.
    #[test]
    fn delete_against_modify_is_a_conflict() {
        for (left, right) in [(None, s("x\nchanged\n")), (s("x\nchanged\n"), None)] {
            let out = fold_worktree(&input(vec![(
                "f.txt",
                FoldPath {
                    base: s("x\ny\n"),
                    left,
                    right,
                },
            )]));
            assert!(
                matches!(&out, FoldOutcome::Skipped(k) if matches!(k.reason, SkipReason::Conflict { .. })),
                "{out:?}"
            );
        }
    }

    /// The worktree deleting a file main left alone folds as a deletion.
    #[test]
    fn a_deletion_main_did_not_touch_folds() {
        let out = fold_worktree(&input(vec![(
            "gone.txt",
            FoldPath {
                base: s("x\n"),
                left: s("x\n"),
                right: None,
            },
        )]));
        let FoldOutcome::Folded { files } = out else {
            panic!("{out:?}");
        };
        assert_eq!(files["gone.txt"], None);
    }

    /// A6 at the engine: a merge result that lacks a side's sealed addition
    /// is refused, with what would be lost, and nothing is folded. (A clean
    /// diff3 keeps both sides' additions, so the case is built with a side
    /// that sealed a line neither merge input carries.)
    #[test]
    fn a6_a_result_missing_a_sealed_line_is_refused_not_folded() {
        let base = lines(4);
        let mut inp = input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&base.replace("line 1\n", "main\n")),
                right: s(&base.replace("line 4\n", "wt\n")),
            },
        )]);
        inp.sides.get_mut("f.txt").unwrap().push((
            "main-spec".into(),
            base.replace("line 2\n", "line 2\nsealed on main, not in left\n"),
        ));
        let out = fold_worktree(&inp);
        let FoldOutcome::Skipped(skip) = out else {
            panic!("A6: refusal expected, got {out:?}");
        };
        assert_eq!(skip.reason, SkipReason::WouldLoseLines);
        assert_eq!(skip.losses[0].spec, "main-spec");
        assert!(
            skip.line().contains("drop 1 sealed line(s) in f.txt"),
            "{}",
            skip.line()
        );
        // An excused removal (a seal that removed it knowingly) is not a loss.
        let mut ok = HashMap::new();
        ok.insert("sealed on main, not in left".to_string(), 1usize);
        let mut by_spec = HashMap::new();
        by_spec.insert("main-spec".to_string(), ok);
        inp.excused.insert("f.txt".into(), by_spec);
        assert!(matches!(fold_worktree(&inp), FoldOutcome::Folded { .. }));
    }

    /// A9, A11: the reasons known before any merge, each one line.
    #[test]
    fn a9_a11_skip_reasons_before_the_merge() {
        let ok = PreFold {
            base_readable: true,
            ..Default::default()
        };
        assert_eq!(skip_before_fold("wt-a", ok), None);
        let two = ["b.txt".to_string(), "a.txt".to_string()];
        let k = skip_before_fold(
            "wt-a",
            PreFold {
                unsealed: &two,
                ..ok
            },
        )
        .unwrap();
        assert_eq!(k.reason, SkipReason::Unsealed);
        assert_eq!(k.paths, vec!["a.txt".to_string(), "b.txt".to_string()]);
        assert_eq!(
            k.line(),
            "worktree wt-a has unsealed changes: a.txt, b.txt; seal them, then finish again"
        );
        let k = skip_before_fold(
            "wt-a",
            PreFold {
                base_readable: false,
                ..ok
            },
        )
        .unwrap();
        assert_eq!(k.reason, SkipReason::NoBase);
        let live = PreFold {
            live_claim: Some(("s1", "agent-x")),
            unsealed: &two,
            base_readable: false,
            ..ok
        };
        let k = skip_before_fold("wt-a", live).unwrap();
        assert_eq!(
            k.reason,
            SkipReason::LiveClaim {
                spec: "s1".into(),
                holder: "agent-x".into()
            },
            "a live claim is named before unsealed changes"
        );
        assert!(
            k.line().contains("'agent-x', which is still running"),
            "{}",
            k.line()
        );
        assert_eq!(
            k.line(),
            "worktree wt-a is live: spec 's1' is claimed by 'agent-x', which is still running; finish again after it stops"
        );
        let gone = PreFold {
            not_this_worktree: Some("/tmp/wt-a"),
            ..live
        };
        let k = skip_before_fold("wt-a", gone).unwrap();
        assert_eq!(
            k.reason,
            SkipReason::NotThisWorktree {
                path: "/tmp/wt-a".into()
            }
        );
        assert!(
            k.line()
                .contains("/tmp/wt-a is no longer a git worktree of this checkout"),
            "{}",
            k.line()
        );
        for k in [
            skip_before_fold(
                "wt-a",
                PreFold {
                    unsealed: &two,
                    ..ok
                },
            )
            .unwrap(),
            skip_before_fold("wt-a", live).unwrap(),
            skip_before_fold("wt-a", gone).unwrap(),
        ] {
            assert!(!k.line().contains('\n'), "one line: {}", k.line());
            assert!(k.line().starts_with("worktree wt-a "), "{}", k.line());
        }
    }

    /// A5: the base is the merge base of main's HEAD and the commit on the
    /// worktree's last seal, so a commit the agent made on its branch after
    /// an earlier seal is the worktree's work, not main deleting it.
    #[cfg(feature = "bridge")]
    #[test]
    fn a5_base_from_the_last_seals_commit_keeps_the_agents_committed_line() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(root)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("f.txt"), lines(10)).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "fork point"]);
        let fork = git(&["rev-parse", "HEAD"]);
        // The worktree's branch: the agent commits a line on it.
        git(&["checkout", "-q", "-b", "wt"]);
        let agent = lines(10).replace("line 9\n", "line 9\nagent committed\n");
        std::fs::write(root.join("f.txt"), &agent).unwrap();
        git(&["commit", "-q", "-am", "agent"]);
        let wt_head = git(&["rev-parse", "HEAD"]);
        // Main moves on.
        git(&["checkout", "-q", "main"]);
        let main = lines(10).replace("line 1\n", "line 1\nmain later\n");
        std::fs::write(root.join("f.txt"), &main).unwrap();
        git(&["commit", "-q", "-am", "main later"]);
        let main_head = git(&["rev-parse", "HEAD"]);

        let base = fold_base_commit(root, &main_head, &wt_head).unwrap();
        assert_eq!(base, fork, "A5: the merge base, not the branch head");
        let base_text = content_at_commit(root, &base, "f.txt").unwrap();
        let right = format!("{agent}sealed after the commit\n");
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: base_text,
                left: s(&main),
                right: s(&right),
            },
        )]));
        let FoldOutcome::Folded { files } = out else {
            panic!("A5: {out:?}");
        };
        let m = files["f.txt"].as_deref().unwrap();
        for l in ["agent committed", "main later", "sealed after the commit"] {
            assert!(m.contains(l), "A5: {l} kept: {m}");
        }
        // The wrong base (the branch head) would read main as deleting the
        // agent's committed line: the reason the base is the merge base.
        let wrong = content_at_commit(root, &wt_head, "f.txt").unwrap();
        let out = fold_worktree(&input(vec![(
            "f.txt",
            FoldPath {
                base: wrong,
                left: s(&main),
                right: s(&right),
            },
        )]));
        if let FoldOutcome::Folded { files } = out {
            assert!(!files["f.txt"]
                .as_deref()
                .unwrap()
                .contains("agent committed"));
        }
        // A commit not in git gives no base (A9 NoBase).
        assert_eq!(
            fold_base_commit(root, &main_head, "0123456789abcdef0123456789abcdef01234567"),
            None
        );
    }

    /// O1 (slice 2 (3)): two worktrees that edit different lines of one file
    /// fold to the same bytes in either order. 200 seeded cases: random
    /// files of 20 to 60 lines, each worktree replacing or inserting lines in
    /// its own band, main editing a third band.
    #[test]
    fn o1_disjoint_edits_fold_to_the_same_bytes_in_either_order() {
        let mut seed: u64 = 0x5eed_2026_1228;
        let mut rnd = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for case in 0..200 {
            let n = 20 + rnd(41) as usize;
            let base: Vec<String> = (1..=n).map(|i| format!("line {i}")).collect();
            // Three bands with a gap of two untouched lines between them.
            let band = n / 3;
            let edit = |rnd: &mut dyn FnMut(u64) -> u64, lo: usize, hi: usize, tag: &str| {
                let mut v = base.clone();
                let mut i = hi.saturating_sub(1);
                while i > lo {
                    match rnd(4) {
                        0 => v[i] = format!("{tag} replaced {i}"),
                        1 => v.insert(i, format!("{tag} inserted {i}")),
                        _ => {}
                    }
                    i -= 1;
                }
                v.join("\n") + "\n"
            };
            let b = base.join("\n") + "\n";
            let main = edit(&mut rnd, 0, band.saturating_sub(2), "main");
            let a = edit(&mut rnd, band + 1, 2 * band - 2, "a");
            let c = edit(&mut rnd, 2 * band + 1, n - 1, "c");
            let fold = |left: &str, right: &str| -> String {
                let out = fold_worktree(&input(vec![(
                    "f.txt",
                    FoldPath {
                        base: s(&b),
                        left: s(left),
                        right: s(right),
                    },
                )]));
                match out {
                    FoldOutcome::Folded { files } => files["f.txt"].clone().unwrap(),
                    FoldOutcome::Unchanged => left.to_string(),
                    FoldOutcome::Skipped(k) => panic!("case {case}: {}", k.line()),
                }
            };
            let ab = fold(&fold(&main, &a), &c);
            let ca = fold(&fold(&main, &c), &a);
            assert_eq!(ab, ca, "case {case}: the order changed the result");
        }
    }

    /// Finding 305: only a removal whose recorded base held the line is
    /// excused, and only for the other specs' sides; a line no seal removed
    /// (or one removed by a seal whose base never held it) is still a loss.
    #[test]
    fn f305_only_informed_removals_by_another_spec_are_excused() {
        let specs = vec!["sa".to_string(), "sb".to_string()];
        let changes = vec![
            (
                "sa".to_string(),
                "x\n".to_string(),
                "x\nadded\n".to_string(),
            ),
            (
                "sb".to_string(),
                "x\nadded\n".to_string(),
                "x\n".to_string(),
            ),
        ];
        let ex = excused_by_seals(&changes, &specs);
        assert_eq!(
            ex["sa"].get("added"),
            Some(&1),
            "sb removed sa's line knowingly"
        );
        assert!(!ex.get("sb").is_some_and(|m| m.contains_key("added")));
        // A seal whose base never held the line excuses nothing.
        let stale = vec![("sb".to_string(), "x\n".to_string(), "x\n".to_string())];
        assert!(excused_by_seals(&stale, &specs)
            .get("sa")
            .is_none_or(|m| m.is_empty()));
        // Through the fold: sa's side holds a line the result lacks; with no
        // excuse it is refused, with sb's informed removal it folds.
        let base = "x\n".to_string();
        let mut inp = input(vec![(
            "f.txt",
            FoldPath {
                base: s(&base),
                left: s(&base),
                right: s("x\nmore\n"),
            },
        )]);
        inp.sides
            .get_mut("f.txt")
            .unwrap()
            .push(("sa".into(), "x\nadded\n".into()));
        assert!(
            matches!(fold_worktree(&inp), FoldOutcome::Skipped(_)),
            "negative"
        );
        inp.excused.insert("f.txt".into(), ex);
        assert!(
            matches!(fold_worktree(&inp), FoldOutcome::Folded { .. }),
            "positive"
        );
    }
}
