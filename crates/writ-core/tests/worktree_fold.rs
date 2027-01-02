//! Sprint 12 item 2, slice 1: planning the fold of one git worktree into
//! main from the store (the glue around `convergence::worktree`). A real git
//! repository with a linked worktree; seals made in the worktree carry
//! `origin`, and the plan is read from the main checkout.
#![cfg(feature = "bridge")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use writ_core::convergence::worktree::{
    apply_worktree_fold, clear_pending_converged, pending_converged, plan_worktree_fold,
    FoldOutcome, SkipReason,
};
use writ_core::seal::{AgentIdentity, AgentType, TaskStatus, Verification};
use writ_core::spec::Spec;
use writ_core::Repository;

fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

struct Fixture {
    _dir: tempfile::TempDir,
    main: PathBuf,
    wt: PathBuf,
    fork: String,
}

/// Main with `f.txt` (10 lines) committed and writ initialised; a linked
/// worktree `wt` on branch `wt` from that commit.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main");
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    fs::write(main.join("f.txt"), lines(10)).unwrap();
    fs::write(main.join(".gitignore"), ".writ/\n").unwrap();
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-q", "-m", "fork point"]);
    let fork = git(&main, &["rev-parse", "HEAD"]);
    Repository::init(&main).unwrap();
    let wt = dir.path().join("wt");
    git(
        &main,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "wt"],
    );
    Fixture {
        _dir: dir,
        main,
        wt,
        fork,
    }
}

fn agent(id: &str) -> AgentIdentity {
    AgentIdentity {
        id: id.to_string(),
        agent_type: AgentType::Agent,
    }
}

/// In the worktree: spec `sw` seals `f.txt` with `content` and is done.
/// Returns the seal id.
fn worktree_seals_and_is_done(f: &Fixture, content: &str) -> String {
    let repo = Repository::discover(&f.wt).unwrap();
    assert!(repo.worktree().is_some(), "fixture: opened as a worktree");
    repo.add_spec(&Spec::new("sw".into(), "sw".into(), String::new()))
        .unwrap();
    fs::write(f.wt.join("f.txt"), content).unwrap();
    let seal = repo
        .seal_paths(
            agent("wkr"),
            "worktree work".into(),
            Some("sw".into()),
            TaskStatus::InProgress,
            Verification::default(),
            &["f.txt".to_string()],
            false,
        )
        .unwrap();
    assert!(seal.origin.is_some(), "fixture: a worktree seal has origin");
    repo.mark_spec_done("sw", Some("done".into())).unwrap();
    seal.id
}

fn workspace(f: &Fixture) -> String {
    Repository::discover(&f.wt)
        .unwrap()
        .worktree()
        .unwrap()
        .workspace()
}

#[test]
fn plan_folds_a_worktree_edit_and_main_edit_of_one_file() {
    let f = fixture();
    let seal = worktree_seals_and_is_done(&f, &lines(10).replace("line 8\n", "worktree\n"));
    // Main moves on with its own commit after the fork.
    fs::write(
        f.main.join("f.txt"),
        lines(10).replace("line 2\n", "main\n"),
    )
    .unwrap();
    git(&f.main, &["commit", "-q", "-am", "main later"]);
    let main = Repository::open(&f.main).unwrap();
    let plan = plan_worktree_fold(&main, &workspace(&f)).unwrap().unwrap();
    assert_eq!(plan.specs, vec!["sw".to_string()]);
    assert_eq!(plan.right_seal.as_deref(), Some(seal.as_str()));
    assert_eq!(
        plan.base_commit.as_deref(),
        Some(f.fork.as_str()),
        "the merge base"
    );
    assert_eq!(plan.branch.as_deref(), Some("wt"));
    let FoldOutcome::Folded { files } = &plan.outcome else {
        panic!("clean fold expected: {:?}", plan.outcome);
    };
    let m = files["f.txt"].as_deref().unwrap();
    assert!(m.contains("main\n") && m.contains("worktree\n"), "{m}");
}

#[test]
fn plan_skips_a_worktree_with_unsealed_changes() {
    let f = fixture();
    worktree_seals_and_is_done(&f, &lines(10).replace("line 8\n", "worktree\n"));
    fs::write(f.wt.join("extra.txt"), "not sealed\n").unwrap();
    let main = Repository::open(&f.main).unwrap();
    let plan = plan_worktree_fold(&main, &workspace(&f)).unwrap().unwrap();
    let FoldOutcome::Skipped(skip) = &plan.outcome else {
        panic!("skip expected: {:?}", plan.outcome);
    };
    assert_eq!(skip.reason, SkipReason::Unsealed);
    assert_eq!(skip.paths, vec!["extra.txt".to_string()]);
}

/// Ruling (CC, 2026-12-27; release check worktree_survival.sh 8): a
/// worktree removed before finish is folded from the store, with a note.
#[test]
fn plan_folds_a_removed_worktree_from_the_store_with_a_note() {
    let f = fixture();
    worktree_seals_and_is_done(&f, &lines(10).replace("line 8\n", "worktree\n"));
    let ws = workspace(&f);
    git(
        &f.main,
        &["worktree", "remove", "--force", f.wt.to_str().unwrap()],
    );
    let main = Repository::open(&f.main).unwrap();
    let plan = plan_worktree_fold(&main, &ws).unwrap().unwrap();
    assert!(plan.path_gone);
    assert_eq!(plan.label(), "worktree wt (../wt)");
    let FoldOutcome::Folded { files } = &plan.outcome else {
        panic!("a fold from the store: {:?}", plan.outcome);
    };
    assert!(files["f.txt"].as_deref().unwrap().contains("worktree\n"));
}

/// A path that exists but is no longer a worktree of this repository is a
/// skip: its files cannot be trusted for the unsealed check.
#[test]
fn plan_skips_a_path_that_is_no_longer_this_repositorys_worktree() {
    let f = fixture();
    worktree_seals_and_is_done(&f, &lines(10).replace("line 8\n", "worktree\n"));
    let ws = workspace(&f);
    git(
        &f.main,
        &["worktree", "remove", "--force", f.wt.to_str().unwrap()],
    );
    fs::create_dir_all(&f.wt).unwrap();
    fs::write(f.wt.join("f.txt"), "someone else's checkout\n").unwrap();
    let main = Repository::open(&f.main).unwrap();
    let plan = plan_worktree_fold(&main, &ws).unwrap().unwrap();
    let FoldOutcome::Skipped(skip) = &plan.outcome else {
        panic!("skip expected: {:?}", plan.outcome);
    };
    assert!(
        matches!(skip.reason, SkipReason::NotThisWorktree { .. }),
        "{:?}",
        skip.reason
    );
    assert!(skip
        .line()
        .starts_with("worktree wt (../wt) not converged: its path "));
}

#[test]
fn plan_skips_a_conflict_naming_the_path() {
    let f = fixture();
    worktree_seals_and_is_done(&f, &lines(10).replace("line 3\n", "worktree\n"));
    fs::write(
        f.main.join("f.txt"),
        lines(10).replace("line 3\n", "main\n"),
    )
    .unwrap();
    git(&f.main, &["commit", "-q", "-am", "main same line"]);
    let main = Repository::open(&f.main).unwrap();
    let plan = plan_worktree_fold(&main, &workspace(&f)).unwrap().unwrap();
    let FoldOutcome::Skipped(skip) = &plan.outcome else {
        panic!("skip expected: {:?}", plan.outcome);
    };
    assert!(matches!(skip.reason, SkipReason::Conflict { .. }));
    assert_eq!(skip.paths, vec!["f.txt".to_string()]);
    assert!(skip
        .line()
        .starts_with("worktree wt (../wt) not converged: changed in "));
}

#[test]
fn nothing_to_plan_while_the_worktree_spec_is_open() {
    let f = fixture();
    let repo = Repository::discover(&f.wt).unwrap();
    repo.add_spec(&Spec::new("sw".into(), "sw".into(), String::new()))
        .unwrap();
    fs::write(f.wt.join("f.txt"), "changed\n").unwrap();
    repo.seal_paths(
        agent("wkr"),
        "open".into(),
        Some("sw".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    let main = Repository::open(&f.main).unwrap();
    assert_eq!(plan_worktree_fold(&main, &workspace(&f)).unwrap(), None);
}

/// A11: an open spec in the worktree claimed by a running holder skips the
/// worktree; a done spec's claim does not (its holder may be the whole
/// session, alive long after the work is done).
#[test]
fn plan_skips_a_worktree_with_a_live_open_claim() {
    let f = fixture();
    worktree_seals_and_is_done(&f, &lines(10).replace("line 8\n", "worktree\n"));
    let repo = Repository::discover(&f.wt).unwrap();
    repo.add_spec(&Spec::new("still".into(), "still".into(), String::new()))
        .unwrap();
    repo.spec_claim("still", "busy-agent").unwrap();
    fs::write(f.wt.join("g.txt"), "in progress\n").unwrap();
    repo.seal_paths(
        agent("busy-agent"),
        "still working".into(),
        Some("still".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["g.txt".to_string()],
        false,
    )
    .unwrap();
    let main = Repository::open(&f.main).unwrap();
    let plan = plan_worktree_fold(&main, &workspace(&f)).unwrap().unwrap();
    let FoldOutcome::Skipped(skip) = &plan.outcome else {
        panic!("skip expected: {:?}", plan.outcome);
    };
    assert_eq!(
        skip.reason,
        SkipReason::LiveClaim {
            spec: "still".into(),
            holder: "busy-agent".into()
        }
    );
}

/// A1 through the store, A8 and A10: the fold writes main's file with both
/// edits and one converge seal whose signed `converged_from` names its
/// inputs; folding again with no new seal is a no op.
#[test]
fn apply_writes_the_fold_and_one_signed_converge_seal_and_is_idempotent() {
    let f = fixture();
    let right = worktree_seals_and_is_done(&f, &lines(10).replace("line 8\n", "worktree\n"));
    fs::write(
        f.main.join("f.txt"),
        lines(10).replace("line 2\n", "main\n"),
    )
    .unwrap();
    git(&f.main, &["commit", "-q", "-am", "main later"]);
    let mut main = Repository::open(&f.main).unwrap();
    let ws = workspace(&f);
    let plan = plan_worktree_fold(&main, &ws).unwrap().unwrap();
    let seal = apply_worktree_fold(&mut main, &plan)
        .unwrap()
        .expect("a converge seal");

    let on_disk = fs::read_to_string(f.main.join("f.txt")).unwrap();
    assert!(
        on_disk.contains("main\n") && on_disk.contains("worktree\n"),
        "{on_disk}"
    );
    assert_eq!(seal.spec_id, None, "a converge seal has no spec");
    assert_eq!(seal.agent.id, "convergence");
    assert_eq!(seal.workspace, "main");
    let cf = seal.converged_from.clone().expect("converged_from");
    assert_eq!(cf.worktree, "wt");
    assert_eq!(cf.branch.as_deref(), Some("wt"));
    assert_eq!(cf.base_commit, f.fork);
    assert_eq!(cf.right_seal, right);
    assert!(cf.resolutions.is_empty());
    assert!(seal.changes.iter().any(|c| c.path == "f.txt"));

    // A8: converged_from is in the signed content.
    let v = main.verify_seal(&seal, None);
    assert!(v.content_hash_valid && v.chain_hash_valid, "{v:?}");
    let mut tampered = seal.clone();
    tampered.converged_from.as_mut().unwrap().base_commit = "0".repeat(40);
    assert!(
        !main.verify_seal(&tampered, None).content_hash_valid,
        "A8: changing converged_from breaks the content hash"
    );

    // Ruling (CC): a converge seal never surfaces as work sealed with no spec.
    assert!(
        main.specless_files().unwrap().is_empty(),
        "the folded file is not 'sealed with no spec': {:?}",
        main.specless_files().unwrap()
    );

    // A10: again, with no new seal: unchanged, no second converge seal.
    let again = plan_worktree_fold(&main, &ws).unwrap().unwrap();
    assert_eq!(again.outcome, FoldOutcome::Unchanged, "A10");
    assert!(apply_worktree_fold(&mut main, &again).unwrap().is_none());
    let after = fs::read_to_string(f.main.join("f.txt")).unwrap();
    assert_eq!(after, on_disk, "A10: main unchanged");
}

/// A skipped plan writes nothing and seals nothing.
#[test]
fn apply_of_a_skipped_plan_writes_nothing() {
    let f = fixture();
    worktree_seals_and_is_done(&f, &lines(10).replace("line 3\n", "worktree\n"));
    fs::write(
        f.main.join("f.txt"),
        lines(10).replace("line 3\n", "main\n"),
    )
    .unwrap();
    git(&f.main, &["commit", "-q", "-am", "main same line"]);
    let mut main = Repository::open(&f.main).unwrap();
    let before = fs::read_to_string(f.main.join("f.txt")).unwrap();
    let plan = plan_worktree_fold(&main, &workspace(&f)).unwrap().unwrap();
    assert!(matches!(plan.outcome, FoldOutcome::Skipped(_)));
    assert!(apply_worktree_fold(&mut main, &plan).unwrap().is_none());
    assert_eq!(fs::read_to_string(f.main.join("f.txt")).unwrap(), before);
}

/// A6, design section 3 rule 2: a converge seal is never evidence that a
/// line was meant to go. A seal carrying `converged_from` that dropped a
/// line another spec sealed leaves that line lost (red), not superseded.
#[test]
fn a6_a_converge_seal_is_never_removal_evidence() {
    use writ_core::convergence::survival::{audit, Against};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut repo = Repository::init(root).unwrap();
    repo.add_spec(&Spec::new("sa".into(), "sa".into(), String::new()))
        .unwrap();
    fs::write(root.join("f.txt"), lines(5)).unwrap();
    repo.seal_paths(
        agent("base"),
        "base".into(),
        None,
        TaskStatus::Complete,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    fs::write(
        root.join("f.txt"),
        lines(5).replace(
            "line 3\n",
            "line 3\nsealed by sa, kept\nsealed by sa, dropped\n",
        ),
    )
    .unwrap();
    repo.seal_paths(
        agent("a"),
        "sa adds a line".into(),
        Some("sa".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    // A converge seal whose recorded base held both lines; it saw sa's
    // version (keeps one of its lines) and drops the other.
    fs::write(
        root.join("f.txt"),
        lines(5).replace("line 3\n", "line 3\nsealed by sa, kept\n"),
    )
    .unwrap();
    repo.set_converged_from(Some(writ_core::seal::ConvergedFrom {
        worktree: "x".into(),
        branch: None,
        base_commit: "0".repeat(40),
        right_seal: "r".into(),
        left_seal: None,
        resolutions: Vec::new(),
    }));
    repo.seal_paths(
        agent("convergence"),
        "converge".into(),
        None,
        TaskStatus::Complete,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    repo.set_converged_from(None);
    let report = audit(&repo, &["sa".to_string()], Against::WorkingTree).unwrap();
    assert_eq!(
        report.lost, 1,
        "rule 2: the line is lost, not superseded by the converge seal: {:?}",
        report.specs
    );
    assert_eq!(report.superseded, 0);
}

/// A7, design section 3 rule 4: an uncommitted spec whose seals were made in
/// a git worktree is audited against that worktree's files, not main's.
#[test]
fn a7_an_open_worktree_spec_is_audited_against_its_worktree() {
    use writ_core::convergence::survival::{audit, Against};
    let f = fixture();
    let repo = Repository::discover(&f.wt).unwrap();
    repo.add_spec(&Spec::new("sw".into(), "sw".into(), String::new()))
        .unwrap();
    fs::write(
        f.wt.join("f.txt"),
        lines(10).replace("line 8\n", "line 8\nonly in the worktree\n"),
    )
    .unwrap();
    repo.seal_paths(
        agent("wkr"),
        "worktree work".into(),
        Some("sw".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    let main = Repository::open(&f.main).unwrap();
    let report = audit(&main, &["sw".to_string()], Against::WorkingTree).unwrap();
    assert_eq!(
        report.lost, 0,
        "rule 4: the worktree's line is in the worktree, not lost: {:?}",
        report.specs
    );
    assert!(
        report.checked >= 1,
        "the line was checked: {:?}",
        report.specs
    );
    // Dropping it in the worktree is a loss.
    fs::write(f.wt.join("f.txt"), lines(10)).unwrap();
    let report = audit(&main, &["sw".to_string()], Against::WorkingTree).unwrap();
    assert_eq!(report.lost, 1, "{:?}", report.specs);
}

/// Design section 3 rule 6: committed specs are audited against the main
/// checkout's HEAD even when survival runs inside a worktree, whose branch
/// forked before the commit and lacks the line.
#[test]
fn rule6_survival_in_a_worktree_judges_committed_specs_on_mains_head() {
    use writ_core::convergence::survival::run_tier;
    let f = fixture();
    let main = Repository::open(&f.main).unwrap();
    main.add_spec(&Spec::new("sm".into(), "sm".into(), String::new()))
        .unwrap();
    fs::write(
        f.main.join("f.txt"),
        lines(10).replace("line 2\n", "line 2\ncommitted on main\n"),
    )
    .unwrap();
    main.seal_paths(
        agent("m"),
        "main work".into(),
        Some("sm".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    main.mark_spec_done("sm", Some("done".into())).unwrap();
    git(&f.main, &["commit", "-q", "-am", "sm"]);
    let head = git(&f.main, &["rev-parse", "HEAD"]);
    main.mark_spec_committed("sm", &head).unwrap();
    let from_main = run_tier(&main).unwrap();
    assert!(from_main.cache.green, "fixture: green from main");
    // In the worktree (forked before that commit), the same verdict.
    let wt = Repository::discover(&f.wt).unwrap();
    let from_wt = run_tier(&wt).unwrap();
    assert!(
        from_wt.cache.green && from_wt.cache.lost == 0,
        "rule 6: the worktree's branch lacking main's committed line is not a loss: {:?}",
        from_wt.cache.findings
    );
}

/// Rule 4 for the cache: an edit in a worktree changes the state the
/// survival cache was keyed on, so the next run audits it (never "cached").
#[test]
fn rule4_an_edit_in_a_worktree_invalidates_the_survival_cache() {
    use writ_core::convergence::survival::run_tier;
    let f = fixture();
    let repo = Repository::discover(&f.wt).unwrap();
    repo.add_spec(&Spec::new("sw".into(), "sw".into(), String::new()))
        .unwrap();
    fs::write(
        f.wt.join("f.txt"),
        lines(10).replace("line 8\n", "line 8\nonly in the worktree\n"),
    )
    .unwrap();
    repo.seal_paths(
        agent("wkr"),
        "worktree work".into(),
        Some("sw".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    let main = Repository::open(&f.main).unwrap();
    assert!(run_tier(&main).unwrap().cache.green, "fixture: green");
    assert!(run_tier(&main).unwrap().cached, "fixture: then cached");
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(f.wt.join("f.txt"), lines(10)).unwrap();
    let run = run_tier(&main).unwrap();
    assert!(!run.cached, "the worktree edit is a change");
    assert_eq!(run.cache.lost, 1, "{:?}", run.cache.findings);
}

/// Finding 298: main's seal of a file a worktree spec also sealed is not
/// refused for "dropping" the worktree's lines: those lines live in the
/// worktree, never in main's file.
#[test]
fn f298_main_is_not_held_to_a_worktree_specs_lines() {
    let f = fixture();
    let wt = Repository::discover(&f.wt).unwrap();
    wt.add_spec(&Spec::new("sw".into(), "sw".into(), String::new()))
        .unwrap();
    wt.spec_claim("sw", "wkr").unwrap();
    fs::write(
        f.wt.join("f.txt"),
        lines(10).replace("line 8\n", "line 8\nworktree line\n"),
    )
    .unwrap();
    wt.seal_paths(
        agent("wkr"),
        "worktree".into(),
        Some("sw".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    let main = Repository::open(&f.main).unwrap();
    main.add_spec(&Spec::new("sm".into(), "sm".into(), String::new()))
        .unwrap();
    fs::write(
        f.main.join("f.txt"),
        lines(10).replace("line 2\n", "main\n"),
    )
    .unwrap();
    let losses = main.foreign_line_losses("sm", "m", "f.txt").unwrap();
    assert!(
        losses.is_empty(),
        "298: main's edit is not held to the worktree's lines: {losses:?}"
    );
}

/// Rule 4 when the worktree is gone: an open spec of a removed worktree is
/// not audited against main's files (it would read every line as lost); its
/// sealed lines stay in the store until finish folds them.
#[test]
fn rule4_an_open_spec_of_a_removed_worktree_is_not_read_as_lost() {
    use writ_core::convergence::survival::{audit, Against};
    let f = fixture();
    let repo = Repository::discover(&f.wt).unwrap();
    repo.add_spec(&Spec::new("sw".into(), "sw".into(), String::new()))
        .unwrap();
    fs::write(
        f.wt.join("f.txt"),
        lines(10).replace("line 8\n", "line 8\nonly in the worktree\n"),
    )
    .unwrap();
    repo.seal_paths(
        agent("wkr"),
        "worktree work".into(),
        Some("sw".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["f.txt".to_string()],
        false,
    )
    .unwrap();
    git(
        &f.main,
        &["worktree", "remove", "--force", f.wt.to_str().unwrap()],
    );
    let main = Repository::open(&f.main).unwrap();
    let report = audit(&main, &["sw".to_string()], Against::WorkingTree).unwrap();
    assert_eq!(report.lost, 0, "{:?}", report.specs);
}

/// Finding 299: a converge seal is pending until a commit carries it, so a
/// finish whose commit failed can carry it on the retry; a fold of the same
/// worktree after that is unchanged and adds no second converge seal.
#[test]
fn f299_a_converge_seal_stays_pending_until_a_commit_carries_it() {
    let f = fixture();
    let right = worktree_seals_and_is_done(&f, &lines(10).replace("line 8\n", "worktree\n"));
    let mut main = Repository::open(&f.main).unwrap();
    let ws = workspace(&f);
    let plan = plan_worktree_fold(&main, &ws).unwrap().unwrap();
    let seal = apply_worktree_fold(&mut main, &plan).unwrap().unwrap();
    let pending = pending_converged(&main, &ws);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].seal, seal.id);
    assert_eq!(pending[0].right_seal, right);
    assert_eq!(pending[0].files, vec!["f.txt".to_string()]);
    assert_eq!(pending[0].dir, "../wt");
    // The retry plans nothing new; the pending record is what it commits.
    let again = plan_worktree_fold(&main, &ws).unwrap().unwrap();
    assert_eq!(again.outcome, FoldOutcome::Unchanged);
    assert_eq!(pending_converged(&main, &ws).len(), 1);
    clear_pending_converged(&main, &ws);
    assert!(pending_converged(&main, &ws).is_empty());
}

/// Slice 2 (1), D1 to D5: a worktree the last finish skipped is a doctor
/// finding and the next action, naming the worktree, its paths and what
/// clears it; it goes when a finish folds it, when the worktree is
/// removed, or when its spec is no longer done and uncommitted.
#[test]
fn d1_to_d5_a_skipped_worktree_is_a_finding_until_it_is_folded_or_gone() {
    use writ_core::convergence::worktree::record_skip;
    use writ_core::doctor::{run, CHECK_WORKTREE_UNCONVERGED};
    let f = fixture();
    worktree_seals_and_is_done(&f, &lines(10).replace("line 3\n", "worktree\n"));
    fs::write(
        f.main.join("f.txt"),
        lines(10).replace("line 3\n", "main\n"),
    )
    .unwrap();
    git(&f.main, &["commit", "-q", "-am", "main same line"]);
    let main = Repository::open(&f.main).unwrap();
    let ws = workspace(&f);
    let hits = |repo: &Repository| {
        run(repo)
            .unwrap()
            .findings
            .into_iter()
            .filter(|x| x.check == CHECK_WORKTREE_UNCONVERGED)
            .collect::<Vec<_>>()
    };
    // D5: no record, no finding.
    assert!(hits(&main).is_empty());
    let plan = plan_worktree_fold(&main, &ws).unwrap().unwrap();
    let FoldOutcome::Skipped(skip) = &plan.outcome else {
        panic!("{:?}", plan.outcome);
    };
    record_skip(&main, &ws, Some(skip));
    // D1: one finding naming the worktree, its directory, the path and the
    // line that clears it; D2: it is the next action.
    let found = hits(&main);
    assert_eq!(found.len(), 1, "{found:?}");
    let msg = &found[0].message;
    assert!(
        msg.starts_with("worktree wt (../wt) not converged: changed in main")
            && msg
                .contains("take main's f.txt line 3 into your copy and seal it with `writ seal --spec sw --paths f.txt`, then finish again")
            && msg.contains("(finish skipped it at "),
        "{msg}"
    );
    assert_eq!(found[0].paths, vec!["f.txt".to_string()]);
    assert!(found[0].fix_command.is_none());
    assert_eq!(&run(&main).unwrap().next_action, msg, "D2: the next action");
    // D3: a finish that folds it clears the record.
    record_skip(&main, &ws, None);
    assert!(hits(&main).is_empty(), "D3");
    // D4: a removed worktree clears it.
    record_skip(&main, &ws, Some(skip));
    assert_eq!(hits(&main).len(), 1);
    git(
        &f.main,
        &["worktree", "remove", "--force", f.wt.to_str().unwrap()],
    );
    assert!(hits(&main).is_empty(), "D4");
}

/// Slice 2 (1), rulings on the fold review: a worktree skipped as live is
/// an info line, not a finding (it clears when its holder stops), and the
/// specs waiting in a skipped worktree are not counted as waiting for
/// `writ finish`.
#[test]
fn d6_a_live_skip_is_info_and_held_specs_do_not_wait_for_finish() {
    use writ_core::convergence::worktree::{record_skip, Skip};
    use writ_core::doctor::{run, CHECK_WORKTREE_UNCONVERGED};
    let f = fixture();
    worktree_seals_and_is_done(&f, &lines(10).replace("line 8\n", "worktree\n"));
    let main = Repository::open(&f.main).unwrap();
    main.add_spec(&Spec::new("sm".into(), "sm".into(), String::new()))
        .unwrap();
    fs::write(f.main.join("g.txt"), "main work\n").unwrap();
    main.seal_paths(
        agent("m"),
        "main work".into(),
        Some("sm".into()),
        TaskStatus::InProgress,
        Verification::default(),
        &["g.txt".to_string()],
        false,
    )
    .unwrap();
    main.mark_spec_done("sm", Some("done".into())).unwrap();
    let ws = workspace(&f);
    let live = Skip {
        worktree: "wt".into(),
        reason: SkipReason::LiveClaim {
            spec: "open".into(),
            holder: "agent-x".into(),
        },
        paths: Vec::new(),
        losses: Vec::new(),
        left_seal: None,
        right_seal: None,
        dir: Some("../wt".into()),
        specs: Vec::new(),
    };
    record_skip(&main, &ws, Some(&live));
    let report = run(&main).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|x| x.check == CHECK_WORKTREE_UNCONVERGED),
        "a live skip is not a finding: {:?}",
        report.findings
    );
    assert!(
        report
            .info
            .iter()
            .any(|l| l.starts_with("worktree wt (../wt) is live: spec 'open'")),
        "{:?}",
        report.info
    );
    assert_eq!(
        report.next_action,
        "a human runs `writ finish`: 1 completed spec(s) wait to be committed (sm)",
        "the worktree's spec sw is not counted as waiting"
    );
}

/// Finding 305: inside one worktree, spec sb deletes a line spec sa added
/// (sb's seal held it in its recorded base): an informed removal, so the
/// fold folds, without the line, instead of skipping the worktree.
#[test]
fn f305_an_informed_removal_inside_one_worktree_folds() {
    let f = fixture();
    let wt = Repository::discover(&f.wt).unwrap();
    let seal = |spec: &str, who: &str, text: &str| {
        fs::write(f.wt.join("f.txt"), text).unwrap();
        wt.seal_paths(
            agent(who),
            format!("{spec} work"),
            Some(spec.into()),
            TaskStatus::InProgress,
            Verification::default(),
            &["f.txt".to_string()],
            false,
        )
        .unwrap();
    };
    for s in ["sa", "sb"] {
        wt.add_spec(&Spec::new(s.into(), s.into(), String::new()))
            .unwrap();
    }
    seal(
        "sa",
        "a",
        &lines(10).replace("line 5\n", "line 5\nadded by sa\n"),
    );
    wt.mark_spec_done("sa", Some("done".into())).unwrap();
    seal("sb", "b", &lines(10));
    wt.mark_spec_done("sb", Some("done".into())).unwrap();
    let main = Repository::open(&f.main).unwrap();
    let plan = plan_worktree_fold(&main, &workspace(&f)).unwrap().unwrap();
    match &plan.outcome {
        // The worktree's net change to f.txt is none: nothing to fold.
        FoldOutcome::Unchanged => {}
        FoldOutcome::Folded { files } => {
            assert!(!files["f.txt"].as_deref().unwrap().contains("added by sa"));
        }
        FoldOutcome::Skipped(k) => panic!("305: an informed removal is not a loss: {}", k.line()),
    }
}
