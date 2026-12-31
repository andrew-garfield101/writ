//! Findings 237 and 239 (0.4.7 item 6): generated files are the user's to
//! commit, said once. Assertions written before the code (retro rule 1);
//! failing tests are `#[ignore]`d with the finding numbers.
//!
//! Ruling (CC, sprint 10 log): `writ init` ends with one line that says the
//! files it generated are the user's to commit; `writ finish` says "N
//! generated files are not committed; git add .claude CLAUDE.md AGENTS.md
//! .mcp.json .gitignore .writignore if teammates should have them" once,
//! when they are untracked (the last two added by CC's ruling on 253).
//! The receipt's "no summary from the agent" stays.
//!
//! Readings (Bri, for CC to confirm):
//! - The init line's exact text is Amis's; asserted on its content: the
//!   last line of init's output, and it says "generated", "commit" and
//!   "yours" (or "your") and names .claude. Only that line is asserted,
//!   because item 5 is changing init's other lines.
//! - "Once" is one line per finish run, printed by every finish while the
//!   files are untracked; whether a second finish in the same state repeats
//!   it is not asserted here.
//! - N counts the untracked files under the paths the line names, as git
//!   lists them. Ruling (CC, 2026-12-12, from finding 253's fixture): init's
//!   .gitignore and .writignore are generated files too, so the line names
//!   six paths: .claude CLAUDE.md AGENTS.md .mcp.json .gitignore .writignore.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

const GENERATED: [&str; 6] = [
    ".claude",
    "CLAUDE.md",
    "AGENTS.md",
    ".mcp.json",
    ".gitignore",
    ".writignore",
];
const FINISH_TAIL: &str = "generated files are not committed; \
                           git add .claude CLAUDE.md AGENTS.md .mcp.json .gitignore .writignore \
                           if teammates should have them";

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
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-g237-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join("app.py"), "print('hi')\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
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

    /// One agent task on app.py, sealed and done, ready to finish.
    fn task(&self, spec: &str, line: &str) {
        let a = Some("alpha");
        self.ok(
            a,
            &["spec", "add", "--id", spec, "--title", spec, "--claim"],
        );
        let app = fs::read_to_string(self.root.join("app.py")).unwrap();
        fs::write(self.root.join("app.py"), format!("{app}{line}\n")).unwrap();
        self.ok(
            a,
            &[
                "seal", "-s", "work", "--agent", "alpha", "--spec", spec, "--paths", "app.py",
            ],
        );
        self.ok(a, &["spec", "done", spec, "--agent", "alpha", "--no-seal"]);
    }

    fn finish(&self) -> String {
        self.ok(None, &["finish", "-y"])
    }

    /// Untracked files under the six generated paths, as git counts them.
    fn untracked_generated(&self) -> usize {
        let mut args = vec!["ls-files", "--others", "--exclude-standard", "--"];
        args.extend_from_slice(&GENERATED);
        self.git(&args).lines().filter(|l| !l.is_empty()).count()
    }
}

fn generated_lines(out: &str) -> Vec<&str> {
    out.lines()
        .filter(|l| l.contains("generated files are not committed"))
        .collect()
}

// ── 237: the init line ─────────────────────────────────────────────────

#[test]
fn f237_init_ends_with_one_line_saying_the_generated_files_are_yours_to_commit() {
    let p = Project::new("init");
    let out = p.writ(None, &["init", "-y"]);
    assert!(out.status.success(), "init: {}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let last = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default();
    let low = last.to_lowercase();
    assert!(
        low.contains("generated")
            && low.contains("commit")
            && (low.contains("yours") || low.contains("your "))
            && last.contains(".claude"),
        "237: init's last line says the generated files (.claude, ...) are yours to commit: {last:?}\n{stdout}"
    );
}

// ── 320: init warns that a worktree made before the commit has no hooks ─

/// Finding 320 (0.4.8 freeze, ruling part D): init leaves the generated
/// files uncommitted, and a git worktree made from HEAD before they are
/// committed has no .claude/settings.json, so no writ hook runs there. Init
/// says so. Proposed sentence (Amis's choice of place; 237 pins init's last
/// line, so this can join that line or precede it): "A git worktree made
/// before you commit these files runs no writ hooks."
#[test]
#[ignore = "finding 320: init does not warn that worktrees made before the commit run no hooks (0.4.8 freeze, Amis)"]
fn f320_init_says_a_worktree_made_before_the_commit_runs_no_writ_hooks() {
    let p = Project::new("init-320");
    let out = p.writ(None, &["init", "-y"]);
    assert!(out.status.success(), "init: {}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let hits: Vec<&str> = stdout
        .lines()
        .filter(|l| {
            let low = l.to_lowercase();
            low.contains("worktree") && low.contains("no writ hook")
        })
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "320: one line says a worktree made before these files are committed runs no writ hooks:\n{stdout}"
    );
}

// ── 239: the finish line ───────────────────────────────────────────────

#[test]
fn f239_finish_names_the_untracked_generated_files_once_with_the_git_add_line() {
    let p = Project::new("finish");
    p.ok(None, &["init", "-y"]);
    p.task("s1", "print('health')");
    let n = p.untracked_generated();
    assert!(n > 0, "fixture: init's generated files are untracked");
    let out = p.finish();
    let lines = generated_lines(&out);
    assert_eq!(lines.len(), 1, "239: finish says it once:\n{out}");
    let want = format!("{n} {FINISH_TAIL}");
    assert!(
        lines[0].contains(&want),
        "239: the line is {want:?}: {}",
        lines[0]
    );
    // Finish commits the task, not the generated files.
    assert_eq!(
        p.untracked_generated(),
        n,
        "the generated files stay untracked"
    );
}

/// Guard (passes on 43042cf): with the generated files committed by the
/// user, finish prints no such line.
#[test]
fn g239_finish_with_the_generated_files_tracked_says_nothing_about_them() {
    let p = Project::new("tracked");
    p.ok(None, &["init", "-y"]);
    let mut add = vec!["add", "--"];
    add.extend_from_slice(&GENERATED);
    p.git(&add);
    p.git(&["commit", "-q", "--no-verify", "-m", "writ init files"]);
    assert_eq!(p.untracked_generated(), 0, "fixture");
    p.task("s1", "print('health')");
    let out = p.finish();
    assert!(generated_lines(&out).is_empty(), "{out}");
}
