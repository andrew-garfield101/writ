//! What `writ status` says about each git worktree (findings 301, 302).
//!
//! A git worktree is shown in its own block, never as a `writ workspace`:
//! its git worktree id (once), its directory relative to the main checkout,
//! its branch, how many paths its specs sealed, and where its work stands
//! against the main checkout's finish: ready (done specs no finish folded
//! yet), committed (the commit that folded it), skipped (the reason the last
//! finish recorded), nothing new, or gone (removed with done work that the
//! next finish still folds from the store).

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::spec::{CommitState, SpecStatus};
use crate::workspace::WorkspaceConfig;
use crate::Repository;

/// One git worktree, as `writ status` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeStatus {
    /// Git's worktree id.
    pub id: String,
    /// Its directory, relative to the main checkout (`../wt-x`,
    /// `.claude/worktrees/cc`).
    pub path: String,
    /// The branch it has checked out; None when detached.
    pub branch: Option<String>,
    /// Distinct paths its specs sealed.
    pub sealed_paths: usize,
    pub state: WorktreeState,
}

/// Where a worktree's work stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorktreeState {
    /// Done specs no finish has folded yet.
    Ready { done_specs: usize },
    /// Folded by the commit `commit` (full sha).
    Committed { commit: String },
    /// The last finish skipped it, for `reason`.
    Skipped { reason: String },
    /// Finding 320: the worktree's git tree has changes (modified, deleted
    /// or untracked, not ignored) that no seal there holds; `no_hooks` when
    /// it has no `.claude/settings.json`, so no writ hook runs in it.
    Unsealed {
        changes: usize,
        /// In JSON only when true, so a worktree with hooks reads as no
        /// hook reason at all.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_hooks: bool,
    },
    /// Finding 315: only open specs; a finish folds them once they are done.
    Waiting { open_specs: usize },
    /// Nothing sealed that a finish would fold.
    NothingNew,
    /// Removed, with done specs the next finish folds from the store.
    Gone { done_specs: usize },
}

impl WorktreeStatus {
    /// The status line's state text.
    pub fn state_text(&self) -> String {
        match &self.state {
            WorktreeState::Ready { done_specs } => format!("ready: {done_specs} done spec(s)"),
            WorktreeState::Committed { commit } => {
                format!("committed in {}", &commit[..commit.len().min(7)])
            }
            WorktreeState::Skipped { reason } => format!("skipped: {reason}"),
            WorktreeState::Unsealed { changes, no_hooks } => {
                let mut t = format!("unsealed: {changes} change(s) no seal holds");
                if *no_hooks {
                    t.push_str("; no writ hook runs there (.claude/settings.json is not in it)");
                }
                t
            }
            WorktreeState::Waiting { open_specs } => format!("waiting: {open_specs} open spec(s)"),
            WorktreeState::NothingNew => "nothing new".to_string(),
            WorktreeState::Gone { .. } => "gone: folds at the next finish".to_string(),
        }
    }
}

/// The main checkout's top: the parent of the store.
fn main_root(repo: &Repository) -> PathBuf {
    repo.writ_dir()
        .parent()
        .unwrap_or(repo.root())
        .to_path_buf()
}

/// Every git worktree of the main checkout, in id order: the live ones git
/// lists, and the removed ones whose workspace still holds done work.
pub fn worktree_statuses(repo: &Repository) -> Vec<WorktreeStatus> {
    let main = main_root(repo);
    let specs = repo.list_specs().unwrap_or_default();
    let mut out = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (id, dir) in live_worktrees(&main) {
        let ws = crate::locate::worktree_workspace_name(&id);
        let branch = crate::locate::worktree_at(&dir).and_then(|w| w.branch());
        seen.insert(ws.clone());
        out.push(status_of(repo, &specs, &main, id, &dir, branch, &ws, false));
    }
    // Removed worktrees: a git-worktree workspace git no longer lists.
    let ws_root = repo.writ_dir().join("workspaces");
    if let Ok(rd) = std::fs::read_dir(&ws_root) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if seen.contains(&name) {
                continue;
            }
            let Some(cfg) = WorkspaceConfig::load(repo.writ_dir(), &name) else {
                continue;
            };
            if !cfg.is_git_worktree() || Path::new(&cfg.path).exists() {
                continue;
            }
            let id = Path::new(&cfg.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.trim_start_matches("wt-").to_string());
            let s = status_of(
                repo,
                &specs,
                &main,
                id,
                Path::new(&cfg.path),
                cfg.branch.clone(),
                &name,
                true,
            );
            if matches!(s.state, WorktreeState::Gone { .. }) {
                out.push(s);
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Finding 320: a live worktree's changes no seal holds, and whether a
/// writ hook can run there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnsealedChanges {
    /// Worktree-relative paths, sorted: modified, deleted or untracked (not
    /// ignored by git or `.writignore`) whose bytes differ from the last
    /// content a seal in the worktree's workspace holds.
    pub paths: Vec<String>,
    /// The worktree has no `.claude/settings.json`, so no writ hook runs.
    pub no_hooks: bool,
}

/// Finding 320: [`UnsealedChanges`] of the worktree at `dir` (workspace
/// `ws`). One `git status` in the worktree (git's stat cache; ignored files
/// never listed), then a hash of each listed path against the workspace
/// index. Writes nothing. `None` when git cannot be run there.
pub fn unsealed_changes(repo: &Repository, dir: &Path, ws: &str) -> Option<UnsealedChanges> {
    let out = std::process::Command::new("git")
        .args([
            // Never refresh the worktree's index: status here only reads.
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ])
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let index = crate::index::Index::load(
        &repo
            .writ_dir()
            .join("workspaces")
            .join(ws)
            .join("index.json"),
    )
    .unwrap_or_default();
    let rules = crate::ignore::IgnoreRules::load(dir);
    let listed: Vec<String> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|e| e.len() > 3)
        .map(|e| String::from_utf8_lossy(&e[3..]).into_owned())
        .filter(|p| !p.ends_with('/') && !rules.is_path_ignored(p))
        .collect();
    // Findings 323 and 326: a path whose bytes equal main's committed
    // content (a `git merge main` there, or hook settings checked out from
    // main) holds nothing of the worktree's own to seal.
    let at_main = main_head_contents(&main_root(repo), &listed);
    // Haris's fold rule (`equals_main_head`): raw bytes equal to the blob
    // main's HEAD holds, or absent from both; no readable HEAD, no match.
    let equal_main =
        |p: &str, bytes: Option<&Vec<u8>>| at_main.as_ref().is_some_and(|m| bytes == m.get(p));
    let mut paths: Vec<String> = listed
        .into_iter()
        .filter(|p| {
            let bytes = std::fs::read(dir.join(p)).ok();
            if equal_main(p, bytes.as_ref()) {
                return false;
            }
            bytes.map(|b| crate::hash::hash_bytes(&b)).as_deref() != index.get_hash(p)
        })
        .collect();
    paths.sort();
    paths.dedup();
    Some(UnsealedChanges {
        paths,
        no_hooks: !dir.join(".claude").join("settings.json").is_file(),
    })
}

/// Each of `paths` as main's HEAD commit holds it (the same rule as the
/// fold's `content_at_commit(main_head, path)`); a path HEAD lacks is left
/// out. `None` when main has no HEAD or its tree cannot be read.
#[cfg(feature = "bridge")]
fn main_head_contents(
    main: &Path,
    paths: &[String],
) -> Option<std::collections::HashMap<String, Vec<u8>>> {
    let mut out = std::collections::HashMap::new();
    let g = git2::Repository::open(main).ok()?;
    let tree = g.head().and_then(|h| h.peel_to_tree()).ok()?;
    for p in paths {
        let Ok(entry) = tree.get_path(Path::new(p)) else {
            continue;
        };
        if let Ok(blob) = g.find_blob(entry.id()) {
            out.insert(p.clone(), blob.content().to_vec());
        }
    }
    Some(out)
}

#[cfg(not(feature = "bridge"))]
fn main_head_contents(
    _main: &Path,
    _paths: &[String],
) -> Option<std::collections::HashMap<String, Vec<u8>>> {
    None
}

/// A worktree's state from its counts, in precedence order: gone, the last
/// finish's skip, done work to fold, open specs (finding 315), the commit
/// that folded it, else nothing new.
fn classify(
    gone: bool,
    unsealed: Option<&UnsealedChanges>,
    skip_reason: Option<String>,
    done: usize,
    open: usize,
    committed: Option<String>,
) -> WorktreeState {
    if gone {
        return if done > 0 {
            WorktreeState::Gone { done_specs: done }
        } else {
            WorktreeState::NothingNew
        };
    }
    if let Some(u) = unsealed.filter(|u| !u.paths.is_empty()) {
        return WorktreeState::Unsealed {
            changes: u.paths.len(),
            no_hooks: u.no_hooks,
        };
    }
    if let Some(reason) = skip_reason {
        return WorktreeState::Skipped { reason };
    }
    if done > 0 {
        return WorktreeState::Ready { done_specs: done };
    }
    if open > 0 {
        return WorktreeState::Waiting { open_specs: open };
    }
    match committed {
        Some(commit) => WorktreeState::Committed { commit },
        None => WorktreeState::NothingNew,
    }
}

#[allow(clippy::too_many_arguments)]
fn status_of(
    repo: &Repository,
    specs: &[crate::spec::Spec],
    main: &Path,
    id: String,
    dir: &Path,
    branch: Option<String>,
    ws: &str,
    gone: bool,
) -> WorktreeStatus {
    let mine: Vec<&crate::spec::Spec> = specs
        .iter()
        .filter(|s| s.workspace.as_deref() == Some(ws))
        .collect();
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for s in &mine {
        for sid in &s.sealed_by {
            if let Ok(seal) = repo.load_seal(sid) {
                paths.extend(seal.changes.iter().map(|c| c.path.clone()));
            }
        }
    }
    let done_uncommitted = mine
        .iter()
        .filter(|s| s.status == SpecStatus::Complete && s.commit_state == CommitState::Uncommitted)
        .count();
    let skip_reason = std::fs::read_to_string(
        repo.writ_dir()
            .join("workspaces")
            .join(ws)
            .join(crate::convergence::worktree::SKIP_RECORD),
    )
    .ok()
    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    .and_then(|v| v["reason"].as_str().map(str::to_string));
    let committed = mine
        .iter()
        .filter(|s| s.commit_state != CommitState::Uncommitted)
        .filter_map(|s| s.commit_hash.clone().map(|h| (s.updated_at, h)))
        .max()
        .map(|(_, h)| h);
    let open = mine
        .iter()
        .filter(|s| {
            s.status != SpecStatus::Complete
                && !matches!(
                    s.lifecycle_state,
                    crate::spec::LifecycleState::Cancelled | crate::spec::LifecycleState::Archived
                )
        })
        .count();
    let unsealed = (!gone).then(|| unsealed_changes(repo, dir, ws)).flatten();
    let state = classify(
        gone,
        unsealed.as_ref(),
        skip_reason,
        done_uncommitted,
        open,
        committed,
    );
    WorktreeStatus {
        id,
        path: relative(main, dir),
        branch,
        sealed_paths: paths.len(),
        state,
    }
}

/// `(id, directory)` of every linked worktree git lists for `main`.
pub fn live_worktrees(main: &Path) -> Vec<(String, PathBuf)> {
    let worktrees_dir = main.join(".git").join("worktrees");
    let Ok(rd) = std::fs::read_dir(&worktrees_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        // `<git dir>/gitdir` names the worktree's `.git` file.
        let Ok(text) = std::fs::read_to_string(e.path().join("gitdir")) else {
            continue;
        };
        let dot_git = PathBuf::from(text.trim());
        let Some(dir) = dot_git.parent() else {
            continue;
        };
        if dir.join(".git").is_file() {
            out.push((id, dir.to_path_buf()));
        }
    }
    out
}

/// `dir` relative to `base`, with `..` where it leaves `base`.
fn relative(base: &Path, dir: &Path) -> String {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (b, d) = (canon(base), canon(dir));
    let bc: Vec<Component> = b.components().collect();
    let dc: Vec<Component> = d.components().collect();
    let common = bc.iter().zip(&dc).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_string(), bc.len() - common).collect();
    parts.extend(
        dc[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_walk_up_and_down() {
        assert_eq!(relative(Path::new("/a/main"), Path::new("/a/wt")), "../wt");
        assert_eq!(
            relative(
                Path::new("/a/main"),
                Path::new("/a/main/.claude/worktrees/cc")
            ),
            ".claude/worktrees/cc"
        );
    }

    /// Finding 315: a worktree whose only spec is open is waiting, not
    /// "nothing new"; done work and a skip still come first.
    #[test]
    fn f315_a_worktree_with_only_open_specs_is_waiting() {
        assert_eq!(
            classify(false, None, None, 0, 1, None),
            WorktreeState::Waiting { open_specs: 1 }
        );
        assert_eq!(
            classify(false, None, None, 0, 2, Some("abc".into())),
            WorktreeState::Waiting { open_specs: 2 }
        );
        assert_eq!(
            classify(false, None, None, 1, 1, None),
            WorktreeState::Ready { done_specs: 1 }
        );
        assert_eq!(
            classify(false, None, Some("live".into()), 0, 1, None),
            WorktreeState::Skipped {
                reason: "live".into()
            }
        );
        assert_eq!(
            classify(false, None, None, 0, 0, None),
            WorktreeState::NothingNew
        );
        // Finding 320: any change no seal holds comes before everything
        // but gone; an empty set changes nothing.
        let u = UnsealedChanges {
            paths: vec!["a.txt".into(), "b.txt".into()],
            no_hooks: true,
        };
        assert_eq!(
            classify(
                false,
                Some(&u),
                Some("live".into()),
                1,
                1,
                Some("abc".into())
            ),
            WorktreeState::Unsealed {
                changes: 2,
                no_hooks: true
            }
        );
        assert_eq!(
            classify(false, Some(&UnsealedChanges::default()), None, 0, 0, None),
            WorktreeState::NothingNew
        );
        assert_eq!(
            classify(true, None, None, 0, 1, None),
            WorktreeState::NothingNew
        );
    }

    #[test]
    fn state_texts_are_the_agreed_strings() {
        let s = |state| WorktreeStatus {
            id: "x".into(),
            path: "../x".into(),
            branch: None,
            sealed_paths: 0,
            state,
        };
        assert_eq!(
            s(WorktreeState::Ready { done_specs: 2 }).state_text(),
            "ready: 2 done spec(s)"
        );
        assert_eq!(
            s(WorktreeState::Committed {
                commit: "0123456789abcdef".into()
            })
            .state_text(),
            "committed in 0123456"
        );
        assert_eq!(
            s(WorktreeState::Skipped {
                reason: "live claim".into()
            })
            .state_text(),
            "skipped: live claim"
        );
        assert_eq!(s(WorktreeState::NothingNew).state_text(), "nothing new");
        assert_eq!(
            s(WorktreeState::Waiting { open_specs: 1 }).state_text(),
            "waiting: 1 open spec(s)"
        );
        assert_eq!(
            s(WorktreeState::Gone { done_specs: 1 }).state_text(),
            "gone: folds at the next finish"
        );
    }
}
