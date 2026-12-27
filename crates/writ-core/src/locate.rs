//! Finding where writ's store is (findings 267, 268).
//!
//! One rule for every entry point (the CLI, the auto seal hook, the Python
//! binding): `WRIT_DIR` when set; otherwise walk up from the starting
//! directory to the first directory that holds `.writ/` or `.git`. A `.git`
//! file there is a linked git worktree: its `gitdir` leads, through git's
//! `commondir`, to the main checkout, whose `.writ/` is the store. Nothing
//! is ever written inside a worktree checkout; the worktree's state lives in
//! main's store under `.writ/workspaces/wt-<git worktree id>/`.
//!
//! Every path to a store goes through this module ([`store_dir`]), so no
//! caller builds `<dir>/.writ` by hand.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{WritError, WritResult};

/// The store directory's name inside a checkout.
pub const STORE_DIR_NAME: &str = ".writ";

/// The environment variable that names a store directly.
pub const WRIT_DIR_ENV: &str = "WRIT_DIR";

/// The store directory of the checkout whose top is `root`. The only place
/// a `.writ` path is built from a checkout path.
pub fn store_dir(root: &Path) -> PathBuf {
    root.join(STORE_DIR_NAME)
}

/// The store a command started in `start` uses, when there is one.
pub fn find_store(start: &Path) -> Option<PathBuf> {
    discover(start).ok().map(|l| l.writ_dir)
}

/// The store a command started in `dir` uses: the discovered one, else
/// `dir/.writ` (whose absence the caller reports).
pub fn store_for(dir: &Path) -> PathBuf {
    find_store(dir).unwrap_or_else(|| store_dir(dir))
}

/// Where per checkout state (caches keyed by path) for the checkout at
/// `root` lives: the store itself for a main checkout, the worktree's own
/// workspace directory for a linked worktree, so two checkouts never share
/// one cache. None without a store.
pub fn state_dir_for(root: &Path) -> Option<PathBuf> {
    let loc = discover(root).ok()?;
    match &loc.worktree {
        Some(wt) => Some(loc.writ_dir.join("workspaces").join(wt.workspace())),
        None => Some(loc.writ_dir),
    }
}

/// The linked git worktree that `start` lies in, if any (its checkout top
/// holds a `.git` file and no store of its own).
pub fn worktree_containing(start: &Path) -> Option<WorktreeInfo> {
    let top = checkout_top(start)?;
    if store_dir(&top).is_dir() {
        return None;
    }
    worktree_at(&top)
}

/// Where a command runs: the checkout top its paths are relative to, and
/// the store it reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Top of the checkout (main's, or a linked worktree's).
    pub root: PathBuf,
    /// The store: `<main>/.writ`, or `WRIT_DIR`.
    pub writ_dir: PathBuf,
    /// Set when `root` is a linked git worktree.
    pub worktree: Option<WorktreeInfo>,
}

/// A linked git worktree, read from git's own files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInfo {
    /// Git's worktree id: the basename of `<common dir>/worktrees/<id>`.
    pub id: String,
    /// The worktree's private git dir (`<common dir>/worktrees/<id>`).
    pub git_dir: PathBuf,
    /// The main checkout's top (the parent of the common dir).
    pub main_root: PathBuf,
}

impl WorktreeInfo {
    /// The branch the worktree has checked out; None when detached.
    pub fn branch(&self) -> Option<String> {
        let head = fs::read_to_string(self.git_dir.join("HEAD")).ok()?;
        head.trim()
            .strip_prefix("ref: refs/heads/")
            .map(str::to_string)
    }

    /// The worktree's HEAD commit (full sha); None when it cannot be read.
    pub fn head_commit(&self) -> Option<String> {
        let head = fs::read_to_string(self.git_dir.join("HEAD")).ok()?;
        let head = head.trim();
        match head.strip_prefix("ref: ") {
            None => is_sha(head).then(|| head.to_string()),
            Some(r) => self.resolve_ref(r),
        }
    }

    /// The writ workspace that holds this worktree's state.
    pub fn workspace(&self) -> String {
        worktree_workspace_name(&self.id)
    }

    fn common_dir(&self) -> Option<PathBuf> {
        common_dir_of(&self.git_dir)
    }

    fn resolve_ref(&self, r: &str) -> Option<String> {
        let mut dirs = vec![self.git_dir.clone()];
        dirs.extend(self.common_dir());
        for d in &dirs {
            if let Ok(s) = fs::read_to_string(d.join(r)) {
                let s = s.trim();
                if is_sha(s) {
                    return Some(s.to_string());
                }
            }
        }
        let packed = fs::read_to_string(self.common_dir()?.join("packed-refs")).ok()?;
        packed.lines().find_map(|l| {
            let (sha, name) = l.split_once(' ')?;
            (name.trim() == r && is_sha(sha)).then(|| sha.to_string())
        })
    }
}

/// The workspace name for git worktree `id`: `wt-` plus the id with every
/// character outside `[a-z0-9-]` replaced by `-`, lowercased.
pub fn worktree_workspace_name(id: &str) -> String {
    let clean: String = id
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("wt-{}", clean.trim_matches('-'))
}

fn is_sha(s: &str) -> bool {
    s.len() >= 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// `<git dir>/commondir`, resolved against the git dir.
fn common_dir_of(git_dir: &Path) -> Option<PathBuf> {
    let rel = fs::read_to_string(git_dir.join("commondir")).ok()?;
    let p = git_dir.join(rel.trim());
    Some(p.canonicalize().unwrap_or(p))
}

/// Read a `.git` file: `gitdir: <path>`, resolved against `top`.
fn gitdir_of_file(top: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(top.join(".git")).ok()?;
    let rel = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("gitdir:"))?;
    let p = top.join(rel.trim());
    Some(p.canonicalize().unwrap_or(p))
}

/// The linked worktree whose top is `top` (a `.git` file whose git dir has
/// a `commondir`), or None for a main checkout or a submodule.
pub fn worktree_at(top: &Path) -> Option<WorktreeInfo> {
    if !top.join(".git").is_file() {
        return None;
    }
    let git_dir = gitdir_of_file(top)?;
    let common = common_dir_of(&git_dir)?;
    // A non bare main repository: the common dir is `<main>/.git`.
    if common.file_name().is_none_or(|n| n != ".git") {
        return None;
    }
    let main_root = common.parent()?.to_path_buf();
    let id = git_dir.file_name()?.to_string_lossy().into_owned();
    Some(WorktreeInfo {
        id,
        git_dir,
        main_root,
    })
}

/// The first directory at or above `start` that holds `.writ/` or `.git`.
fn checkout_top(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|d| store_dir(d).is_dir() || d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Find the store for a command started in `start` (see the module docs).
///
/// Errors: [`WritError::NotARepo`] when no store is found;
/// [`WritError::WorktreeWithoutStore`] when `start` is in a linked git
/// worktree whose main checkout has no store.
pub fn discover(start: &Path) -> WritResult<Location> {
    discover_with(start, std::env::var_os(WRIT_DIR_ENV).map(PathBuf::from))
}

/// [`discover`] with the `WRIT_DIR` value given (tests).
pub fn discover_with(start: &Path, writ_dir_env: Option<PathBuf>) -> WritResult<Location> {
    // `start` is used as given (not canonicalised), so a checkout opened at
    // its own top keeps the path its caller knows it by.
    let start = start.to_path_buf();
    if let Some(dir) = writ_dir_env.filter(|d| !d.as_os_str().is_empty()) {
        if !dir.is_dir() {
            return Err(WritError::NotARepo);
        }
        let root = checkout_top(&start).unwrap_or(start);
        let worktree = worktree_at(&root);
        return Ok(Location {
            root,
            writ_dir: dir,
            worktree,
        });
    }
    let top = checkout_top(&start).ok_or(WritError::NotARepo)?;
    if store_dir(&top).is_dir() {
        return Ok(Location {
            writ_dir: store_dir(&top),
            root: top,
            worktree: None,
        });
    }
    match worktree_at(&top) {
        Some(wt) if store_dir(&wt.main_root).is_dir() => Ok(Location {
            root: top,
            writ_dir: store_dir(&wt.main_root),
            worktree: Some(wt),
        }),
        Some(wt) => Err(WritError::WorktreeWithoutStore {
            main_root: wt.main_root.display().to_string(),
        }),
        None => Err(WritError::NotARepo),
    }
}

/// A path the user typed in `cwd`, as a path relative to `root` with `/`
/// separators. A relative path is resolved against `cwd` (git's rule), an
/// absolute one taken as is; `.` and `..` are folded without touching the
/// file system. A path outside `root` is returned unchanged, so the
/// caller's own check names it.
pub fn relative_to_root(root: &Path, cwd: &Path, typed: &str) -> String {
    let joined = if Path::new(typed).is_absolute() {
        PathBuf::from(typed)
    } else {
        cwd.join(typed)
    };
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    for c in joined.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            other => parts.push(other.as_os_str().to_os_string()),
        }
    }
    let normal: PathBuf = parts.iter().collect();
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    match normal.strip_prefix(&root) {
        Ok(rel) => {
            let s = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if s.is_empty() {
                ".".to_string()
            } else {
                s
            }
        }
        Err(_) => typed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn main_with_worktree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let base = d.path().canonicalize().unwrap();
        let main = base.join("main");
        fs::create_dir_all(main.join("sub")).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        fs::write(main.join("f.txt"), "f\n").unwrap();
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-q", "-m", "base"]);
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feat-x", "../wt-one"],
        );
        fs::create_dir_all(store_dir(&main)).unwrap();
        (d, main, base.join("wt-one"))
    }

    #[test]
    fn f268_a_subdirectory_finds_the_store_above_it() {
        let (_d, main, _) = main_with_worktree();
        let loc = discover_with(&main.join("sub"), None).unwrap();
        assert_eq!(loc.root, main);
        assert_eq!(loc.writ_dir, store_dir(&main));
        assert!(loc.worktree.is_none());
    }

    #[test]
    fn f267_a_worktree_finds_mains_store_through_git() {
        let (_d, main, wt) = main_with_worktree();
        let loc = discover_with(&wt, None).unwrap();
        assert_eq!(loc.root, wt);
        assert_eq!(loc.writ_dir, store_dir(&main));
        let info = loc.worktree.unwrap();
        assert_eq!(info.id, "wt-one");
        assert_eq!(info.main_root, main);
        assert_eq!(info.branch().as_deref(), Some("feat-x"));
        assert_eq!(info.head_commit().map(|s| s.len()), Some(40));
        assert_eq!(info.workspace(), "wt-wt-one");
    }

    #[test]
    fn f267_a_worktree_of_a_main_with_no_store_names_main() {
        let (_d, main, wt) = main_with_worktree();
        fs::remove_dir_all(store_dir(&main)).unwrap();
        match discover_with(&wt, None) {
            Err(WritError::WorktreeWithoutStore { main_root }) => {
                assert_eq!(main_root, main.display().to_string())
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn f268_writ_dir_wins_over_discovery() {
        let (_d, main, wt) = main_with_worktree();
        let other = main.parent().unwrap().join("elsewhere");
        fs::create_dir_all(&other).unwrap();
        let loc = discover_with(&wt, Some(other.clone())).unwrap();
        assert_eq!(loc.writ_dir, other);
        assert_eq!(loc.root, wt);
        let _ = main;
    }

    #[test]
    fn nothing_found_is_not_a_repo() {
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(
            discover_with(d.path(), None),
            Err(WritError::NotARepo)
        ));
    }

    #[test]
    fn typed_paths_resolve_against_cwd_then_the_root() {
        let root = Path::new("/r");
        assert_eq!(
            relative_to_root(root, Path::new("/r/sub"), "g.txt"),
            "sub/g.txt"
        );
        assert_eq!(
            relative_to_root(root, Path::new("/r/sub"), "../f.txt"),
            "f.txt"
        );
        assert_eq!(relative_to_root(root, Path::new("/r"), "./a/b"), "a/b");
        assert_eq!(
            relative_to_root(root, Path::new("/r/sub"), "/r/x.txt"),
            "x.txt"
        );
        assert_eq!(relative_to_root(root, Path::new("/elsewhere"), "y"), "y");
    }

    #[test]
    fn workspace_names_are_sanitised() {
        assert_eq!(worktree_workspace_name("Feat_X.1"), "wt-feat-x-1");
    }
}
