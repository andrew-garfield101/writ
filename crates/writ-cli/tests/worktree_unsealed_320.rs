//! Finding 320 (Bri's 0.4.8 S1 persona run on e00f47c, release blocker):
//! `writ init` leaves its generated files uncommitted, so a worktree made
//! from HEAD has no .claude/settings.json; no hook runs there and an agent's
//! edits are never sealed. Status read the worktree as "nothing new",
//! doctor was clean, finish committed main's work and said nothing of the
//! worktree. Assertions written before the code (retro rule 1); failing
//! tests are `#[ignore]`d with 320.
//!
//! Ruling (CC, 2026-12-31), four parts; this file holds (B) and (C):
//! (B) doctor: a red `worktree_unsealed` finding, not for any agent, whose
//!     message names the worktree, the count of unsealed changes and that
//!     the generated files are uncommitted, and whose fix tells a human to
//!     commit the generated files on main and check them out in the
//!     worktree (the parts are asserted, not the exact command: Amis's).
//! (C) finish: such a worktree is skipped whole with one line under the
//!     Worktrees heading naming it and the unsealed count; HEAD holds none
//!     of its files; the dry run shows the same line.
//! (A) is in status_worktrees.rs, (D) in finish_generated_237.rs.
//!
//! Fixture: init, the generated files left uncommitted, `git worktree add
//! ../wt -b b`, a tracked file edited and an untracked one added in the
//! worktree, no hook run (2 unsealed changes).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::Value;

fn numbered(prefix: &str, edits: &[(usize, &str)]) -> String {
    (1..=10)
        .map(|i| match edits.iter().find(|(k, _)| *k == i) {
            Some((_, s)) => format!("{s}\n"),
            None => format!("{prefix} {i}\n"),
        })
        .collect()
}

struct Project {
    base: PathBuf,
    main: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(&self.base);
        }
    }
}

impl Project {
    /// main/ with a.txt, c.txt; `writ init -y` with its generated files
    /// left uncommitted; worktree ../wt on branch b with a.txt edited and
    /// new.txt added, no hook run.
    fn new(tag: &str) -> (Self, PathBuf) {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let raw =
            std::env::temp_dir().join(format!("writ-wt320-{tag}-{}-{nanos}", std::process::id()));
        for d in ["main", "home", "bin"] {
            fs::create_dir_all(raw.join(d)).unwrap();
        }
        let base = raw.canonicalize().unwrap();
        let p = Self {
            main: base.join("main"),
            home: base.join("home"),
            bin: base.join("bin"),
            base,
        };
        #[cfg(unix)]
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_writ"), p.bin.join("writ")).unwrap();
        p.git(&p.main, &["init", "-q", "-b", "main"]);
        p.git(&p.main, &["config", "user.name", "fixture"]);
        p.git(
            &p.main,
            &["config", "user.email", "fixture@example.invalid"],
        );
        write(&p.main.join("a.txt"), &numbered("a", &[]));
        write(&p.main.join("c.txt"), &numbered("c", &[]));
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "-m", "base"]);
        p.ok(&p.main, None, &["init", "-y"]);
        p.git(&p.main, &["worktree", "add", "-q", "../wt", "-b", "b"]);
        let wt = p.base.join("wt");
        assert!(
            !wt.join(".claude/settings.json").exists(),
            "fixture: the generated files are not in the worktree"
        );
        write(
            &wt.join("a.txt"),
            &numbered("a", &[(4, "a 4 edited in wt")]),
        );
        write(&wt.join("new.txt"), "new in wt\n");
        (p, wt)
    }

    fn cmd(&self, program: &str, cwd: &Path, agent: Option<&str>) -> Command {
        let mut c = Command::new(program);
        c.current_dir(cwd)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", self.bin.display()),
            )
            .env("HOME", &self.home)
            .env("TMPDIR", std::env::temp_dir())
            .env("WRIT_EXCLUDES_FILE", self.home.join("no-global-excludes"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("WRIT_AGENT_ID", a);
        }
        c
    }

    fn writ(&self, cwd: &Path, agent: Option<&str>, args: &[&str]) -> Output {
        self.cmd(self.bin.join("writ").to_str().unwrap(), cwd, agent)
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, cwd: &Path, agent: Option<&str>, args: &[&str]) -> String {
        let out = self.writ(cwd, agent, args);
        assert!(
            out.status.success(),
            "writ {args:?} in {} failed ({:?}):\n{}",
            cwd.display(),
            out.status.code(),
            text(&out)
        );
        text(&out)
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.cmd("git", cwd, None).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Main's own done spec: c.txt line 2 changed, sealed, done, so finish
    /// has something of main's to commit.
    fn main_work(&self) {
        let a = Some("am");
        self.ok(
            &self.main,
            a,
            &["spec", "add", "--id", "sm", "--title", "sm", "--claim"],
        );
        write(
            &self.main.join("c.txt"),
            &numbered("c", &[(2, "c 2 from main")]),
        );
        self.ok(
            &self.main,
            a,
            &[
                "seal", "-s", "work", "--agent", "am", "--spec", "sm", "--paths", "c.txt",
            ],
        );
        self.ok(
            &self.main,
            a,
            &[
                "spec",
                "done",
                "sm",
                "--agent",
                "am",
                "-s",
                "done",
                "--no-seal",
            ],
        );
    }
}

fn write(p: &Path, s: &str) {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(p, s).unwrap();
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Collects failures so one test reports every check.
#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    fn check(&mut self, ok: bool, msg: impl FnOnce() -> String) {
        if !ok {
            self.0.push(msg());
        }
    }
    fn assert_none(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n\n"));
    }
}

/// The count of 2 unsealed changes, worded as "2 unsealed" or "2 change".
fn two(s: &str) -> bool {
    let l = s.to_lowercase();
    l.contains("2 unsealed") || l.contains("2 change")
}

/// Lines of the finish "Worktrees:" block that name worktree `wt`.
fn wt_block_lines(out: &str) -> Vec<String> {
    out.lines()
        .skip_while(|l| l.trim() != "Worktrees:")
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter(|l| l.contains("worktree wt (../wt)"))
        .map(str::to_string)
        .collect()
}

// ── (B) doctor ─────────────────────────────────────────────────────────

#[test]
#[ignore = "finding 320: doctor is clean while a worktree holds unsealed changes and no hooks (0.4.8 freeze, Amis)"]
fn doctor_reports_a_worktree_with_unsealed_changes_red_for_a_human() {
    let (p, _wt) = Project::new("doctor");
    let out = p.writ(&p.main, None, &["doctor", "--format", "json"]);
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("doctor --format json ({e}):\n{}", text(&out)));
    let found: Vec<Value> = v["findings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| f["check"] == "worktree_unsealed")
        .collect();
    let mut f = Failures::default();
    f.check(found.len() == 1, || {
        format!("320: one worktree_unsealed finding: {:#}", v["findings"])
    });
    if let Some(x) = found.first() {
        let msg = x["message"].as_str().unwrap_or_default().to_string();
        let low = msg.to_lowercase();
        f.check(x["severity"] == "red", || {
            format!("320: severity red: {x:#}")
        });
        f.check(x["anyone_may_fix"] == false, || {
            format!("320: not for any agent to fix: {x:#}")
        });
        f.check(msg.contains("wt") && two(&msg), || {
            format!("320: the message names the worktree and the count 2: {msg:?}")
        });
        f.check(
            low.contains("generated") && low.contains("uncommitted"),
            || format!("320: the message says the generated files are uncommitted: {msg:?}"),
        );
        let fix = format!("{} {}", x["fix_command"].as_str().unwrap_or_default(), msg);
        let low_fix = fix.to_lowercase();
        f.check(
            low_fix.contains("commit")
                && (fix.contains(".claude") || low_fix.contains("generated")),
            || format!("320: the fix says to commit the generated files on main: {fix:?}"),
        );
        f.check(fix.contains("../wt") && low_fix.contains("check"), || {
            format!("320: the fix says to check them out in the worktree ../wt: {fix:?}")
        });
    }
    f.assert_none();
}

// ── (C) finish ─────────────────────────────────────────────────────────

#[test]
#[ignore = "finding 320: finish commits main's work and says nothing of a worktree with unsealed changes (0.4.8 freeze, Amis)"]
fn finish_skips_a_worktree_with_unsealed_changes_whole_with_one_line() {
    let (p, _wt) = Project::new("finish");
    p.main_work();
    let base = p.git(&p.main, &["rev-parse", "HEAD"]).trim().to_string();
    let out = p.writ(&p.main, None, &["finish", "-y"]);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let lines = wt_block_lines(&stdout);
    let mut f = Failures::default();
    f.check(out.status.code() == Some(1), || {
        format!(
            "320: finish exits 1 when it skips a worktree:\n{}",
            text(&out)
        )
    });
    f.check(
        lines.len() == 1
            && lines[0].trim_start().starts_with('✗')
            && lines[0].to_lowercase().contains("unsealed")
            && two(&lines[0]),
        || format!("320: one ✗ line under Worktrees names wt (../wt) and its 2 unsealed changes: {lines:?}\n{stdout}"),
    );
    let head = p.git(&p.main, &["rev-parse", "HEAD"]).trim().to_string();
    f.check(head != base, || {
        format!("320: main's own work still commits:\n{}", text(&out))
    });
    let files = p.git(&p.main, &["show", "--name-only", "--format=", "HEAD"]);
    f.check(!files.lines().any(|l| l == "new.txt"), || {
        format!("320: HEAD holds no file of the worktree: {files}")
    });
    let a = p.git(&p.main, &["show", "HEAD:a.txt"]);
    f.check(!a.contains("a 4 edited in wt"), || {
        format!("320: HEAD's a.txt lacks the worktree's edit:\n{a}")
    });
    f.check(
        p.git(&p.main, &["show", "HEAD:c.txt"])
            .contains("c 2 from main"),
        || "320: main's c.txt change is committed".to_string(),
    );
    f.assert_none();
}

#[test]
#[ignore = "finding 320: the dry run says nothing of a worktree with unsealed changes (0.4.8 freeze, Amis)"]
fn the_dry_run_shows_the_same_unsealed_worktree_line() {
    let (p, _wt) = Project::new("dry");
    p.main_work();
    let dry = p.writ(&p.main, None, &["finish", "--dry-run"]);
    let dry_lines = wt_block_lines(&String::from_utf8_lossy(&dry.stdout));
    let real = p.writ(&p.main, None, &["finish", "-y"]);
    let real_lines = wt_block_lines(&String::from_utf8_lossy(&real.stdout));
    let mut f = Failures::default();
    f.check(
        dry_lines.len() == 1 && dry_lines[0].to_lowercase().contains("unsealed"),
        || {
            format!(
                "320: the dry run has the unsealed line for wt:\n{}",
                text(&dry)
            )
        },
    );
    f.check(dry_lines == real_lines, || {
        format!("320: the dry run's line equals finish's: {dry_lines:?} vs {real_lines:?}")
    });
    f.assert_none();
}

// ── Guard ──────────────────────────────────────────────────────────────

/// Guard (holds on e00f47c): with no worktree changes, finish commits main's
/// work and exits 0; the uncommitted generated files alone never make a
/// worktree unsealed.
#[test]
fn guard_a_clean_worktree_without_hooks_does_not_block_finish() {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let (p, wt) = Project::new(&format!("clean-{nanos}"));
    // Undo the fixture's worktree edits: a clean worktree.
    p.git(&wt, &["checkout", "--", "a.txt"]);
    fs::remove_file(wt.join("new.txt")).unwrap();
    p.main_work();
    let out = p.writ(&p.main, None, &["finish", "-y"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(p
        .git(&p.main, &["show", "HEAD:c.txt"])
        .contains("c 2 from main"));
}
