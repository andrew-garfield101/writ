//! Finding 255 (0.4.7 plan item 18): `writ finish` stages what it says.
//! Assertions written before the code (retro rule 1); failing tests are
//! `#[ignore]`d with 255.
//!
//! Probe (Amis, 2026-12-13, brew 0.4.6, reproduced by Bri on da3afd7):
//! after `writ init -y --bare` and a hand `git add .gitignore && git
//! commit`, git shows only `?? .writignore`; `writ status` lists .gitignore
//! as "not in any seal ... will be included in writ finish"; `finish
//! --dry-run` offers `git add .` and `git commit -m "writ: no changes (0
//! files)"` with ".gitignore" as the one file to stage; `finish -y` commits
//! "writ: no changes (0 files)" containing .writignore, not .gitignore.
//!
//! Ruling (CC): finish computes the staging list once and the dry run
//! prints exactly that list; the subject counts what is staged; a "no
//! changes (0 files)" commit is never made (an empty list is "nothing to
//! commit", said once); for the six paths init writes, status and finish
//! trust git, so a file git has committed and unchanged is not pending and
//! never offered.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

struct Project {
    root: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

impl Project {
    /// The 255 shape: app.py committed, `writ init -y --bare` by a person,
    /// then the person commits init's .gitignore with git by hand.
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-f255-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join("app.py"), "print('hi')\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok(None, &["init", "-y", "--bare"]);
        p.git(&["add", ".gitignore"]);
        p.git(&["commit", "-q", "--no-verify", "-m", "gitignore by hand"]);
        assert!(
            !p.git(&["status", "--porcelain", "--", ".gitignore"])
                .contains(".gitignore"),
            "fixture: git has .gitignore committed and unchanged"
        );
        p
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// `agent` None: a person at a shell.
    fn writ(&self, agent: Option<&str>, args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_writ"));
        c.args(args)
            .current_dir(&self.root)
            .env_remove("WRIT_AGENT_ID")
            .env_remove("WRIT_FORMAT")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("WRIT_AGENT_ID", a);
        }
        c.output().unwrap()
    }

    fn ok(&self, agent: Option<&str>, args: &[&str]) -> String {
        let out = self.writ(agent, args);
        assert!(out.status.success(), "writ {args:?}:\n{}", text(&out));
        text(&out)
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Paths in the HEAD commit and its subject.
    fn head_commit(&self) -> (BTreeSet<String>, String) {
        let files = self
            .git(&["show", "--name-only", "--format=", "HEAD"])
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        let subject = self.git(&["log", "-1", "--format=%s"]).trim().to_string();
        (files, subject)
    }
}

/// The "Files that would be staged (N):" list of a dry run (empty when the
/// dry run prints none).
fn staged_list(out: &str) -> BTreeSet<String> {
    out.lines()
        .skip_while(|l| !l.starts_with("Files that would be staged"))
        .skip(1)
        .take_while(|l| l.starts_with("  ") && !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .collect()
}

/// The shape where the dry run and the real finish disagree on 2556863: a
/// person's unsealed edit to app.py and no spec, on top of the 255 shape.
fn unsealed_edit(tag: &str) -> Project {
    let p = Project::new(tag);
    fs::write(p.root.join("app.py"), "print('hi')\nprint('u')\n").unwrap();
    p
}

// ── (a) the six init paths trust git ───────────────────────────────────

#[test]
#[ignore = "finding 255: a .gitignore committed by hand is still pending to writ (0.4.7 item 18, Amis)"]
fn f255_a_gitignore_git_has_committed_is_not_pending_or_offered() {
    let p = Project::new("trust");
    let v: serde_json::Value =
        serde_json::from_slice(&p.writ(None, &["status", "--format", "json"]).stdout).unwrap();
    assert!(
        !v["untracked_changes"].to_string().contains(".gitignore"),
        "255 (a): status does not list .gitignore as a pending change: {}",
        v["untracked_changes"]
    );
    let human = p.ok(None, &["status", "--format", "human"]);
    assert!(
        !human
            .lines()
            .any(|l| l.contains(".gitignore") && l.contains("not in any seal")),
        "255 (a): status human does not list .gitignore:\n{human}"
    );
    let dry = p.ok(None, &["finish", "--dry-run"]);
    assert!(
        !staged_list(&dry).contains(".gitignore"),
        "255 (a): finish --dry-run does not offer .gitignore:\n{dry}"
    );
}

// ── (b) the dry run's list is what finish commits ──────────────────────

#[test]
#[ignore = "finding 255: finish --dry-run lists different files than finish -y commits (0.4.7 item 18, Amis)"]
fn f255_dry_run_list_equals_the_files_finish_commits() {
    let p = unsealed_edit("same-list");
    let dry = p.ok(None, &["finish", "--dry-run"]);
    let listed = staged_list(&dry);
    let before = p.head();
    let real = p.ok(None, &["finish", "-y"]);
    let committed = if p.head() == before {
        BTreeSet::new()
    } else {
        p.head_commit().0
    };
    assert_eq!(
        listed, committed,
        "255 (b): the dry run lists exactly what finish commits\n--- dry run\n{dry}\n--- finish -y\n{real}"
    );
}

// ── (c) never a "no changes (0 files)" commit ──────────────────────────

#[test]
#[ignore = "finding 255: finish makes a 'writ: no changes (0 files)' commit (0.4.7 item 18, Amis)"]
fn f255_nothing_to_stage_is_nothing_to_commit_and_head_does_not_move() {
    let p = Project::new("empty");
    let before = p.head();
    let dry = p.ok(None, &["finish", "--dry-run"]);
    let real = p.ok(None, &["finish", "-y"]);
    for (what, out) in [("dry run", &dry), ("finish -y", &real)] {
        assert!(
            !out.contains("no changes (0 files)"),
            "255 (c): {what} never proposes a 'no changes (0 files)' commit:\n{out}"
        );
    }
    assert_eq!(p.head(), before, "255 (c): HEAD does not move:\n{real}");
    assert_eq!(
        real.matches("othing to commit").count(),
        1,
        "255 (c): finish says nothing to commit, once:\n{real}"
    );
}

// ── (d) the subject's count is the commit's ────────────────────────────

#[test]
#[ignore = "finding 255: the finish subject's file count is not the number of files committed (0.4.7 item 18, Amis)"]
fn f255_subject_file_count_equals_the_files_in_the_commit() {
    let p = unsealed_edit("count");
    let before = p.head();
    let real = p.ok(None, &["finish", "-y"]);
    if p.head() == before {
        // Nothing committed (an unsealed edit with no spec left out): no
        // subject to check; (b) covers the list.
        return;
    }
    let (files, subject) = p.head_commit();
    let n: Option<usize> = subject
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| !w.is_empty())
        .and_then(|w| w.parse().ok())
        .filter(|_| subject.contains(" file"));
    if let Some(n) = n {
        assert_eq!(
            n,
            files.len(),
            "255 (d): the subject {subject:?} counts the {} file(s) committed ({files:?})\n{real}",
            files.len()
        );
    }
    assert!(
        !subject.contains("no changes"),
        "255 (d): a commit with files is not 'no changes': {subject:?} {files:?}"
    );
}

// ── Guards ─────────────────────────────────────────────────────────────

/// Guard (passes on da3afd7): with a done spec, the dry run's list is the
/// commit's file list.
#[test]
fn g255_with_a_done_spec_the_dry_run_list_is_what_finish_commits() {
    let p = Project::new("spec");
    let a = Some("alpha");
    p.ok(
        a,
        &[
            "spec",
            "add",
            "--id",
            "s1",
            "--title",
            "add health",
            "--claim",
        ],
    );
    fs::write(p.root.join("app.py"), "print('hi')\nprint('h')\n").unwrap();
    p.ok(
        a,
        &[
            "seal", "-s", "work", "--agent", "alpha", "--spec", "s1", "--paths", "app.py",
        ],
    );
    p.ok(a, &["spec", "done", "s1", "--agent", "alpha", "--no-seal"]);
    let listed = staged_list(&p.ok(None, &["finish", "--dry-run"]));
    p.ok(None, &["finish", "-y"]);
    let (committed, subject) = p.head_commit();
    assert_eq!(listed, committed);
    assert_eq!(subject, "writ: add health");
}

/// Guard (passes on da3afd7): a tracked file git and writ agree is
/// unchanged is never offered.
#[test]
fn g255_an_unchanged_tracked_file_is_never_offered() {
    let p = Project::new("unchanged");
    let dry = p.ok(None, &["finish", "--dry-run"]);
    assert!(!staged_list(&dry).contains("app.py"), "{dry}");
}
