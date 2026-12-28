//! Finding 267: a linked git worktree opened through discovery has its own
//! workspace in the main store, seeded from its git HEAD, so its state lists
//! only real changes (never its `.git` file), and its seals carry a signed
//! `origin`.
#![cfg(feature = "bridge")]

use std::fs;
use std::path::Path;
use std::process::Command;

use writ_core::seal::{AgentIdentity, AgentType, TaskStatus, Verification};
use writ_core::Repository;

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

#[test]
fn f267_worktree_state_lists_only_real_changes_and_seals_carry_origin() {
    let d = tempfile::tempdir().unwrap();
    let base = d.path().canonicalize().unwrap();
    let main = base.join("main");
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    fs::write(main.join("f.txt"), "one\n").unwrap();
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-q", "-m", "base"]);
    Repository::init_project(&main).unwrap();
    git(
        &main,
        &["worktree", "add", "-q", "-b", "feat-x", "../wt-one"],
    );
    let wt = base.join("wt-one");

    let schema = |dir: &Path| {
        writ_core::migrate::RepoVersion::load(&dir.join(".writ"))
            .unwrap()
            .unwrap()
            .schema_version
    };
    assert_eq!(schema(&main), 3, "a store with no worktree seal stays v3");
    let repo = Repository::discover(&wt).unwrap();
    assert_eq!(repo.root(), wt.as_path());
    let state = repo.state().unwrap();
    assert!(
        state.changes.is_empty(),
        "a fresh worktree has no changes: {:?}",
        state.changes.iter().map(|c| &c.path).collect::<Vec<_>>()
    );

    fs::write(wt.join("f.txt"), "one\ntwo\n").unwrap();
    let paths: Vec<String> = repo
        .state()
        .unwrap()
        .changes
        .iter()
        .map(|c| c.path.clone())
        .collect();
    assert_eq!(paths, vec!["f.txt".to_string()]);

    let seal = repo
        .seal_paths(
            AgentIdentity {
                id: "alpha".into(),
                agent_type: AgentType::Agent,
            },
            "wt work".into(),
            None,
            TaskStatus::InProgress,
            Verification::default(),
            &["f.txt".to_string()],
            false,
        )
        .unwrap();
    assert_eq!(seal.workspace, "wt-wt-one");
    // Mixed versions (option B): the first seal with an origin marks the
    // store v4, so a 0.4.7 writ refuses it at open.
    assert_eq!(
        schema(&main),
        writ_core::migrate::WORKTREE_SEAL_SCHEMA_VERSION
    );
    assert!(writ_core::migrate::check_schema_supported(4).is_ok());
    let err = writ_core::migrate::check_schema_supported(5)
        .unwrap_err()
        .to_string();
    assert!(err.contains("supports up to v4"), "{err}");
    let origin = seal.origin.clone().expect("origin");
    assert_eq!(origin.worktree, "wt-one");
    assert_eq!(origin.branch.as_deref(), Some("feat-x"));
    assert_eq!(origin.head_commit.len(), 40);
    // The seal's old content is the worktree's HEAD content.
    let old = seal.changes[0].old_hash.clone().expect("old hash");
    assert_eq!(repo.object_content(&old).unwrap(), b"one\n");
    // Main's own state is untouched.
    let main_repo = Repository::discover(&main).unwrap();
    assert!(main_repo.state().unwrap().changes.is_empty());
}
