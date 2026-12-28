//! Finding 263 (0.4.7 plan item 19, found by Haris): a git worktree at
//! `.claude/worktrees/x` inside a writ repo. The hook walks up from the
//! worktree to main's `.writ` and seals the edit as the main path
//! `.claude/worktrees/x/f.txt`, and `writ finish` commits that copy onto
//! main with survival green, although `git add` of the path stages nothing.
//! Assertions written before the code (retro rule 1); failing tests are
//! `#[ignore]`d with 263.
//!
//! Rule (CC, item 19), two clauses:
//! 1. A path git ignores (`.gitignore`, `.git/info/exclude`, the global
//!    excludes file) is never sealed by the hook or by a hand
//!    `writ seal --paths`, never listed by status as pending, never staged
//!    by finish's dry run or commit, and hooks.log records the skip with
//!    the reason.
//! 2. A path inside a directory below the repo root that holds its own
//!    `.git` (a worktree, or any embedded repo) gets the same treatment,
//!    and hooks.log records that skip with its own reason, separate from
//!    the ignore reason.
//!
//! Clause 2 exists because Claude Code 2.1.304 does not exclude
//! `.claude/worktrees` at all: EnterWorktree made `.claude/worktrees/x`
//! (branch `worktree-x`, locked) and wrote nothing to `.gitignore`,
//! `.git/info/exclude` or the global excludes; `git check-ignore` exits 1
//! on a file in it, and `git add` of that file exits 0 and stages nothing
//! (evidence: TEAM_WRIT_DOCS/evidence/0.4.8-hooks). Our own repo hides it
//! only because its `.gitignore` has `.claude/`.
//!
//! Fixtures, built the way Claude Code builds them:
//! - `IgnoredWorktree`: `.gitignore` has `.claude/` (as in writ's repo) and
//!   a worktree at `.claude/worktrees/x` (Haris's shape).
//! - `BareWorktree`: the same worktree, nothing ignored (Claude Code's
//!   default).
//! - `Ignored(source)`: a plain directory `notes/`, no worktree, ignored by
//!   one of git's three sources.
//!
//! Hook firings use the commands `writ init -y` registers, with `sh -c` and
//! the documented stdin; a subagent in a worktree fires them with its cwd
//! (process and stdin) in the worktree, as captured in the 0.4.8 survey.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

const AGENT: &str = "alpha";
const SESSION: &str = "sess-263";
const WT: &str = ".claude/worktrees/x";
/// A new file the agent writes inside the worktree.
const WT_NEW: &str = ".claude/worktrees/x/f.txt";
/// A tracked file of main, edited inside the worktree's checkout.
const WT_APP: &str = ".claude/worktrees/x/app.txt";
/// The ignored, not nested, file.
const NOTE: &str = "notes/f.txt";
/// Main's tracked file (the guards).
const APP: &str = "app.txt";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Source {
    Gitignore,
    InfoExclude,
    GlobalExcludes,
}

const SOURCES: [Source; 3] = [
    Source::Gitignore,
    Source::InfoExclude,
    Source::GlobalExcludes,
];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    IgnoredWorktree,
    BareWorktree,
    Ignored(Source),
}

struct Project {
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            // Worktree metadata lives in main's .git; removing the base
            // removes both.
            let _ = fs::remove_dir_all(self.root.parent().unwrap());
        }
    }
}

impl Project {
    fn new(tag: &str, shape: Shape) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("writ-f263-{tag}-{}-{nanos}", std::process::id()));
        let (root, home, bin) = (base.join("repo"), base.join("home"), base.join("bin"));
        for d in [&root, &home, &bin] {
            fs::create_dir_all(d).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_writ"), bin.join("writ")).unwrap();
        let p = Self { root, home, bin };
        p.git_ok(&["init", "-q", "-b", "main"]);
        p.git_ok(&["config", "user.name", "fixture"]);
        p.git_ok(&["config", "user.email", "fixture@example.invalid"]);
        p.write("README.md", "# fixture\n");
        p.write(APP, "one\ntwo\nthree\n");
        p.git_ok(&["add", "-A"]);
        p.git_ok(&["commit", "-q", "-m", "init"]);
        p.ok(None, &["init", "-y"]);
        p.git_ok(&["add", "-A"]);
        p.git_ok(&["commit", "-q", "--no-verify", "-m", "writ init"]);
        match shape {
            Shape::IgnoredWorktree => {
                p.append(".gitignore", ".claude/\n");
                p.git_ok(&["add", ".gitignore"]);
                p.git_ok(&["commit", "-q", "--no-verify", "-m", "ignore .claude"]);
                p.add_worktree();
            }
            Shape::BareWorktree => p.add_worktree(),
            Shape::Ignored(source) => {
                fs::create_dir_all(p.path("notes")).unwrap();
                match source {
                    Source::Gitignore => {
                        p.append(".gitignore", "notes/\n");
                        p.git_ok(&["add", ".gitignore"]);
                        p.git_ok(&["commit", "-q", "--no-verify", "-m", "ignore notes"]);
                    }
                    Source::InfoExclude => p.append(".git/info/exclude", "notes/\n"),
                    Source::GlobalExcludes => {
                        fs::create_dir_all(p.home.join(".config/git")).unwrap();
                        fs::write(p.global_excludes(), "notes/\n").unwrap();
                    }
                }
                p.write(NOTE, "scratch\n");
            }
        }
        p.assert_git_view(shape);
        p
    }

    /// `git worktree add` the way Claude Code's EnterWorktree does it:
    /// branch `worktree-x`, locked.
    fn add_worktree(&self) {
        self.git_ok(&["worktree", "add", "-q", "-b", "worktree-x", WT, "HEAD"]);
        self.git_ok(&["worktree", "lock", WT]);
    }

    /// The fixture means what it says, in git's own terms.
    fn assert_git_view(&self, shape: Shape) {
        let ignored = |rel: &str| {
            self.cmd("git", None)
                .args(["check-ignore", "-q", "--no-index", rel])
                .status()
                .unwrap()
                .success()
        };
        match shape {
            Shape::IgnoredWorktree => assert!(ignored(WT_NEW), "fixture: git ignores {WT_NEW}"),
            Shape::BareWorktree => {
                assert!(!ignored(WT_NEW), "fixture: git does not ignore {WT_NEW}")
            }
            Shape::Ignored(s) => assert!(ignored(NOTE), "fixture: git ignores {NOTE} by {s:?}"),
        }
    }

    fn global_excludes(&self) -> PathBuf {
        self.home.join(".config/git/ignore")
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn write(&self, rel: &str, content: &str) {
        if let Some(d) = self.path(rel).parent() {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(self.path(rel), content).unwrap();
    }

    fn append(&self, rel: &str, line: &str) {
        let mut f = fs::File::options()
            .create(true)
            .append(true)
            .open(self.path(rel))
            .unwrap();
        f.write_all(line.as_bytes()).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path(rel)).unwrap_or_default()
    }

    /// A process in this fixture's world: its HOME (so git's default
    /// global excludes is the fixture's `~/.config/git/ignore`), no system
    /// git config, `agent` by WRIT_AGENT_ID or a person at a shell.
    fn cmd(&self, program: &str, agent: Option<&str>) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.root)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", self.bin.display()),
            )
            .env("HOME", &self.home)
            .env("TMPDIR", std::env::temp_dir())
            .env("WRIT_EXCLUDES_FILE", self.global_excludes())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("WRIT_AGENT_ID", a);
        }
        c
    }

    fn writ(&self, agent: Option<&str>, args: &[&str]) -> Output {
        self.cmd(self.bin.join("writ").to_str().unwrap(), agent)
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, agent: Option<&str>, args: &[&str]) -> String {
        let out = self.writ(agent, args);
        assert!(
            out.status.success(),
            "writ {args:?} as {agent:?} failed ({:?}):\n{}",
            out.status.code(),
            text(&out)
        );
        text(&out)
    }

    fn git_ok(&self, args: &[&str]) -> String {
        let out = self.cmd("git", None).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The writ hook commands registered on `event` whose matcher covers
    /// `tool`.
    fn hook_commands(&self, event: &str, tool: Option<&str>) -> Vec<String> {
        let s: Value =
            serde_json::from_str(&self.read(".claude/settings.json")).expect("settings.json");
        let mut out = vec![];
        for e in s["hooks"][event].as_array().into_iter().flatten() {
            if let Some(t) = tool {
                if !matcher_covers(e.get("matcher").and_then(Value::as_str), t) {
                    continue;
                }
            }
            for h in e["hooks"].as_array().into_iter().flatten() {
                if let Some(c) = h["command"].as_str().filter(|c| c.contains("writ")) {
                    out.push(c.to_string());
                }
            }
        }
        assert!(!out.is_empty(), "no writ hook on {event} {tool:?}");
        out
    }

    /// Fire every writ hook on `event` from `cwd` (process and stdin).
    fn fire(&self, cwd: &Path, event: &str, tool: Option<&str>, extra: Value) -> Vec<String> {
        let mut stdin = json!({
            "session_id": SESSION,
            "transcript_path": format!("/tmp/claude-fixture/{SESSION}.jsonl"),
            "cwd": cwd.display().to_string(),
            "permission_mode": "bypassPermissions",
            "hook_event_name": event,
        });
        if let (Some(m), Some(x)) = (stdin.as_object_mut(), extra.as_object()) {
            for (k, v) in x {
                m.insert(k.clone(), v.clone());
            }
        }
        let mut told = vec![];
        for c in self.hook_commands(event, tool) {
            let mut child = self
                .cmd("sh", Some(AGENT))
                .current_dir(cwd)
                .env("CLAUDE_PROJECT_DIR", &self.root)
                .env("CLAUDE_CODE_SESSION_ID", SESSION)
                .arg("-c")
                .arg(&c)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(stdin.to_string().as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.status.code(), Some(0), "hook exit: {}", text(&out));
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    if let Some(ctx) = v["hookSpecificOutput"]["additionalContext"].as_str() {
                        told.push(ctx.to_string());
                    }
                }
            }
        }
        told
    }

    /// The agent writes `rel` and its Edit tool's PostToolUse fires, with
    /// the hook's cwd at `cwd` (the worktree, for a subagent in one).
    fn edit(&self, cwd: &Path, rel: &str, content: &str) -> Vec<String> {
        self.write(rel, content);
        let abs = self.path(rel).display().to_string();
        self.fire(
            cwd,
            "PostToolUse",
            Some("Edit"),
            json!({"tool_name": "Edit", "tool_use_id": "toolu_263_edit",
                   "tool_input": {"file_path": abs, "old_string": "a", "new_string": "b"},
                   "tool_response": {"filePath": abs, "success": true},
                   "agent_id": "a263f263f263f2630", "agent_type": "general-purpose"}),
        )
    }

    /// A Bash call from `cwd` whose command writes `rel` (named in the
    /// command, so text evidence is there too).
    fn bash_write(&self, cwd: &Path, rel: &str, content: &str) -> Vec<String> {
        let name = Path::new(rel).file_name().unwrap().to_str().unwrap();
        let command = format!("printf 'x\\n' > {name}");
        let extra = |with_response: bool| {
            let mut v = json!({"tool_name": "Bash", "tool_use_id": "toolu_263_bash",
                "tool_input": {"command": command},
                "agent_id": "a263f263f263f2630", "agent_type": "general-purpose"});
            if with_response {
                v["tool_response"] = json!({"stdout": "", "stderr": "", "interrupted": false});
            }
            v
        };
        self.fire(cwd, "PreToolUse", Some("Bash"), extra(false));
        std::thread::sleep(Duration::from_millis(30));
        self.write(rel, content);
        std::thread::sleep(Duration::from_millis(30));
        self.fire(cwd, "PostToolUse", Some("Bash"), extra(true))
    }

    fn stop(&self, cwd: &Path) {
        self.fire(cwd, "Stop", None, json!({"stop_hook_active": false}));
    }

    fn wt(&self) -> PathBuf {
        self.path(WT)
    }

    fn hooks_log(&self) -> Vec<Value> {
        self.read(".writ/hooks.log")
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect()
    }

    fn seals(&self) -> Vec<Value> {
        let out = self.writ(
            None,
            &["log", "--all", "--format", "json", "--limit", "500"],
        );
        serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    /// Paths any seal (other than the baseline import) records under
    /// `prefix`.
    fn sealed_under(&self, prefix: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .seals()
            .iter()
            .filter(|s| s["agent"]["id"] != "writ-bridge")
            .flat_map(|s| s["changes"].as_array().cloned().unwrap_or_default())
            .filter_map(|c| c["path"].as_str().map(str::to_string))
            .filter(|p| p.starts_with(prefix))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn sealed(&self, rel: &str) -> bool {
        self.sealed_under(rel).iter().any(|p| p == rel)
    }

    fn head(&self) -> String {
        self.git_ok(&["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Paths of every commit since `base` on main.
    fn committed_since(&self, base: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .git_ok(&["diff", "--name-only", base, "HEAD"])
            .lines()
            .map(str::to_string)
            .collect();
        v.sort();
        v
    }

    /// Paths `writ status --format json` reports as pending in any field.
    fn status_json(&self) -> Value {
        let out = self.writ(None, &["status", "--format", "json"]);
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("status json: {e}\n{}", text(&out)))
    }

    /// Auto specs (`auto` block set) that no seal names.
    fn empty_auto_specs(&self, sealed_specs: &[String]) -> Vec<String> {
        let v: Value = serde_json::from_slice(
            &self
                .writ(None, &["spec", "status", "--format", "json"])
                .stdout,
        )
        .unwrap_or(Value::Null);
        v.as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|s| !s["auto"].is_null())
            .filter_map(|s| s["id"].as_str().map(str::to_string))
            .filter(|id| !sealed_specs.contains(id))
            .collect()
    }

    /// Spec the hook sealed into (the auto spec), done so finish takes it.
    fn done_all_open_specs(&self) {
        let v: Value = serde_json::from_slice(
            &self
                .writ(None, &["spec", "status", "--format", "json"])
                .stdout,
        )
        .unwrap_or(Value::Null);
        let specs = v
            .as_array()
            .cloned()
            .or_else(|| v["specs"].as_array().cloned())
            .unwrap_or_default();
        for s in specs {
            let (Some(id), Some(st)) = (s["id"].as_str(), s["status"].as_str()) else {
                continue;
            };
            if !st.eq_ignore_ascii_case("complete") {
                let _ = self.writ(
                    Some(AGENT),
                    &["spec", "done", id, "--agent", AGENT, "--no-seal"],
                );
            }
        }
    }
}

fn matcher_covers(matcher: Option<&str>, tool: &str) -> bool {
    match matcher.map(str::trim) {
        None | Some("") | Some("*") | Some(".*") => true,
        Some(m) => m
            .trim_start_matches('^')
            .trim_end_matches('$')
            .trim_start_matches('(')
            .trim_end_matches(')')
            .split('|')
            .any(|t| t.trim() == tool),
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// The "Files that would be staged (N):" list of a finish dry run.
fn staged_list(out: &str) -> Vec<String> {
    out.lines()
        .skip_while(|l| !l.starts_with("Files that would be staged"))
        .skip(1)
        .take_while(|l| l.starts_with("  ") && !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .collect()
}

/// Hook records that skipped `rel` (relative or absolute path, `path` or
/// `paths`).
fn skips_of<'a>(log: &'a [Value], rel: &str) -> Vec<&'a Value> {
    let hit = |v: &Value| {
        v.as_str()
            .is_some_and(|s| s == rel || s.ends_with(&format!("/{rel}")))
    };
    log.iter()
        .filter(|r| r["outcome"] == "skipped")
        .filter(|r| hit(&r["path"]) || r["paths"].as_array().is_some_and(|ps| ps.iter().any(hit)))
        .collect()
}

/// The reason a record gives (`reason`, else `detail`), lowercased.
fn reason(r: &Value) -> String {
    r["reason"]
        .as_str()
        .or_else(|| r["detail"].as_str())
        .unwrap_or_default()
        .to_lowercase()
}

/// Collects failures so one test reports every case it checks.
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

// ── The hook ───────────────────────────────────────────────────────────

/// Guard (passes on 41cb247; clause 1 already holds for the seal): a
/// subagent in `.claude/worktrees/x` ignored by `.gitignore` (this repo's
/// layout) edits files; nothing under it is sealed. Djo's front1d saw the
/// same ("ignored path"); the live W1 seal was the unignored layout.
#[test]
fn g263_hook_edit_in_an_ignored_worktree_is_not_sealed() {
    let p = Project::new("hook-ign-wt", Shape::IgnoredWorktree);
    p.edit(&p.wt(), WT_NEW, "new in worktree\n");
    p.edit(&p.wt(), WT_APP, "one\ntwo\nthree\nfour\n");
    p.stop(&p.wt());
    assert_eq!(
        p.sealed_under(".claude/"),
        Vec::<String>::new(),
        "263: nothing under {WT} is sealed; hooks.log:\n{:#?}",
        p.hooks_log()
    );
}

/// Clause 2: the same worktree with nothing ignored (Claude Code's
/// default), Edit tool.
#[test]
fn f263_hook_edit_in_an_unignored_worktree_is_not_sealed() {
    let p = Project::new("hook-bare-wt", Shape::BareWorktree);
    p.edit(&p.wt(), WT_NEW, "new in worktree\n");
    p.edit(&p.wt(), WT_APP, "one\ntwo\nthree\nfour\n");
    p.stop(&p.wt());
    assert_eq!(
        p.sealed_under(".claude/"),
        Vec::<String>::new(),
        "263: nothing under {WT} is sealed; hooks.log:\n{:#?}",
        p.hooks_log()
    );
}

/// Clause 2, Bash: a Bash window opened in the worktree writes a file
/// there (the command names it).
#[test]
fn f263_hook_bash_write_in_a_worktree_is_not_sealed() {
    let mut f = Failures::default();
    for shape in [Shape::BareWorktree, Shape::IgnoredWorktree] {
        let p = Project::new("hook-bash-wt", shape);
        p.bash_write(&p.wt(), WT_NEW, "x\n");
        p.stop(&p.wt());
        let sealed = p.sealed_under(".claude/");
        f.check(sealed.is_empty(), || {
            format!("263 {shape:?}: nothing under {WT} is sealed, got {sealed:?}")
        });
    }
    f.assert_none();
}

/// Guard (passes on 41cb247): clause 1, every source git reads, no
/// worktree, Edit and Bash: nothing is sealed.
#[test]
fn g263_hook_never_seals_a_path_git_ignores() {
    let mut f = Failures::default();
    for source in SOURCES {
        let p = Project::new("hook-ign", Shape::Ignored(source));
        p.edit(&p.root, NOTE, "edited by the agent\n");
        p.bash_write(&p.root, "notes/g.txt", "x\n");
        p.stop(&p.root);
        let sealed = p.sealed_under("notes/");
        f.check(sealed.is_empty(), || {
            format!("263 {source:?}: nothing under notes/ is sealed, got {sealed:?}")
        });
    }
    f.assert_none();
}

// ── A hand seal ────────────────────────────────────────────────────────

/// Guard (passes on 41cb247): clause 1 for a hand seal, every source.
#[test]
fn g263_hand_seal_never_seals_a_path_git_ignores() {
    let mut f = Failures::default();
    for source in SOURCES {
        let p = Project::new("hand-ign", Shape::Ignored(source));
        p.ok(
            Some(AGENT),
            &["spec", "add", "--id", "s263", "--title", "notes", "--claim"],
        );
        let out = p.writ(
            Some(AGENT),
            &[
                "seal", "-s", "notes", "--agent", AGENT, "--spec", "s263", "--paths", NOTE,
            ],
        );
        f.check(!p.sealed(NOTE), || {
            format!(
                "263 {source:?}: {NOTE} is not sealed by hand:\n{}",
                text(&out)
            )
        });
        f.check(text(&out).contains(NOTE), || {
            format!(
                "263 {source:?}: the seal output names {NOTE} as left out:\n{}",
                text(&out)
            )
        });
    }
    f.assert_none();
}

#[test]
fn f263_hand_seal_never_seals_a_path_inside_a_worktree() {
    let mut f = Failures::default();
    for shape in [Shape::BareWorktree, Shape::IgnoredWorktree] {
        let p = Project::new("hand-wt", shape);
        p.write(WT_NEW, "new in worktree\n");
        p.ok(
            Some(AGENT),
            &["spec", "add", "--id", "s263", "--title", "wt", "--claim"],
        );
        let out = p.writ(
            Some(AGENT),
            &[
                "seal", "-s", "wt", "--agent", AGENT, "--spec", "s263", "--paths", WT_NEW,
            ],
        );
        f.check(!p.sealed(WT_NEW), || {
            format!(
                "263 {shape:?}: {WT_NEW} is not sealed by hand:\n{}",
                text(&out)
            )
        });
        f.check(text(&out).contains(WT_NEW), || {
            format!(
                "263 {shape:?}: the seal output names {WT_NEW} as left out:\n{}",
                text(&out)
            )
        });
    }
    f.assert_none();
}

// ── Status ─────────────────────────────────────────────────────────────

/// A worktree's checkout and new files are not pending work in main, in
/// status json or human.
#[test]
fn f263_status_never_lists_a_worktree_or_ignored_path_as_pending() {
    let mut f = Failures::default();
    let shapes = [
        Shape::BareWorktree,
        Shape::IgnoredWorktree,
        Shape::Ignored(Source::Gitignore),
        Shape::Ignored(Source::InfoExclude),
        Shape::Ignored(Source::GlobalExcludes),
    ];
    for shape in shapes {
        let p = Project::new("status", shape);
        if matches!(shape, Shape::BareWorktree | Shape::IgnoredWorktree) {
            p.write(WT_NEW, "new in worktree\n");
            p.write(WT_APP, "one\ntwo\nthree\nfour\n");
        }
        let v = p.status_json();
        let json = v.to_string();
        let human = p.ok(None, &["status", "--format", "human"]);
        if let Shape::Ignored(_) = shape {
            let prefix = "notes/";
            f.check(!json.contains(prefix), || {
                format!("263 {shape:?}: status json lists nothing under {prefix}: {json}")
            });
            f.check(!human.contains(prefix), || {
                format!("263 {shape:?}: status human lists nothing under {prefix}:\n{human}")
            });
            continue;
        }
        // Worktree shapes: since 301/302 the Worktrees block names the
        // worktree's directory (status_worktrees.rs covers it), so this
        // checks the worktree's own files: none is main's pending work.
        for file in [WT_NEW, WT_APP] {
            f.check(!json.contains(file), || {
                format!("263 {shape:?}: status json lists no {file}: {json}")
            });
            f.check(!human.contains(file), || {
                format!("263 {shape:?}: status human lists no {file}:\n{human}")
            });
        }
        let pending = v["untracked_changes"].as_array().map_or(0, |a| a.len());
        f.check(pending == 0, || {
            format!(
                "263 {shape:?}: untracked_changes is empty: {}",
                v["untracked_changes"]
            )
        });
    }
    f.assert_none();
}

// ── Finish ─────────────────────────────────────────────────────────────

#[test]
fn f263_finish_dry_run_never_stages_a_worktree_or_ignored_path() {
    let mut f = Failures::default();
    for shape in [
        Shape::BareWorktree,
        Shape::IgnoredWorktree,
        Shape::Ignored(Source::Gitignore),
    ] {
        let p = Project::new("dry", shape);
        let prefix = match shape {
            Shape::Ignored(_) => "notes/",
            _ => {
                // Haris's path to the commit: the hook's seal, then done.
                p.edit(&p.wt(), WT_NEW, "new in worktree\n");
                p.stop(&p.wt());
                ".claude/"
            }
        };
        // A real change in main too, so the dry run has a list to print.
        p.edit(&p.root, APP, "one\ntwo\nthree\nmain\n");
        p.stop(&p.root);
        p.done_all_open_specs();
        let dry = p.ok(None, &["finish", "--dry-run"]);
        let listed = staged_list(&dry);
        f.check(!listed.iter().any(|l| l.starts_with(prefix)), || {
            format!("263 {shape:?}: the dry run stages nothing under {prefix}: {listed:?}\n{dry}")
        });
        f.check(!dry.contains(WT_NEW) && !dry.contains(NOTE), || {
            format!("263 {shape:?}: the dry run does not offer {WT_NEW} or {NOTE} anywhere:\n{dry}")
        });
    }
    f.assert_none();
}

/// Haris's end to end: the hook's seal, the spec done, `finish -y`. Main's
/// commit carries no worktree path, git's index has none, and the
/// worktree's own copy is untouched.
#[test]
fn f263_finish_never_commits_a_worktree_or_ignored_path() {
    let mut f = Failures::default();
    for shape in [
        Shape::IgnoredWorktree,
        Shape::BareWorktree,
        Shape::Ignored(Source::Gitignore),
    ] {
        let p = Project::new("commit", shape);
        let base = p.head();
        let (prefix, file) = match shape {
            Shape::Ignored(_) => {
                p.edit(&p.root, NOTE, "edited by the agent\n");
                ("notes/", NOTE)
            }
            _ => {
                p.edit(&p.wt(), WT_NEW, "new in worktree\n");
                (".claude/", WT_NEW)
            }
        };
        p.edit(&p.root, APP, "one\ntwo\nthree\nmain\n");
        p.stop(&p.root);
        p.done_all_open_specs();
        let out = p.ok(None, &["finish", "-y"]);
        let committed = p.committed_since(&base);
        f.check(!committed.iter().any(|c| c.starts_with(prefix)), || {
            format!("263 {shape:?}: main's commit has nothing under {prefix}: {committed:?}\n{out}")
        });
        let index = p.git_ok(&[
            "ls-files",
            "--",
            if prefix == ".claude/" { WT } else { prefix },
        ]);
        f.check(index.trim().is_empty(), || {
            format!("263 {shape:?}: git's index has nothing under {prefix}: {index}")
        });
        f.check(!out.contains(file), || {
            format!("263 {shape:?}: finish's receipt does not name {file} as committed:\n{out}")
        });
    }
    f.assert_none();
}

// ── No empty auto spec (Djo's W4, part of item 19) ─────────────────────

/// When the hook skips every path of a firing (ignored, or in a nested
/// repo), it leaves no auto spec with no seals behind. On 41cb247 the
/// ignored Edit is logged `unchanged` and an empty pending auto spec stays.
#[test]
fn f263_a_skipped_hook_firing_leaves_no_empty_auto_spec() {
    let mut f = Failures::default();
    for shape in [
        Shape::Ignored(Source::Gitignore),
        Shape::IgnoredWorktree,
        Shape::BareWorktree,
    ] {
        let p = Project::new("no-empty-spec", shape);
        match shape {
            Shape::Ignored(_) => p.edit(&p.root, NOTE, "edited by the agent\n"),
            _ => p.edit(&p.wt(), WT_NEW, "new in worktree\n"),
        };
        let sealed_specs: Vec<String> = p
            .seals()
            .iter()
            .filter_map(|s| s["spec_id"].as_str().map(str::to_string))
            .collect();
        let empty = p.empty_auto_specs(&sealed_specs);
        f.check(empty.is_empty(), || {
            format!("263 {shape:?}: no auto spec without seals is left: {empty:?}")
        });
    }
    f.assert_none();
}

// ── hooks.log ──────────────────────────────────────────────────────────

/// The skip is recorded with its reason, and the two reasons differ: an
/// ignored path says ignored; a path in a nested repo says so on its own.
#[test]
fn f263_hooks_log_records_the_skip_with_its_own_reason() {
    let mut f = Failures::default();

    let ign = Project::new("log-ign", Shape::Ignored(Source::InfoExclude));
    ign.edit(&ign.root, NOTE, "edited by the agent\n");
    let log = ign.hooks_log();
    let ign_skips = skips_of(&log, NOTE);
    f.check(
        ign_skips.iter().any(|r| reason(r).contains("ignore")),
        || format!("263: a skip record for {NOTE} says it is ignored: {log:#?}"),
    );

    // Fired from main's own directory: since sprint 12 item 1 (finding 267)
    // a hook fired from inside the worktree seals the edit into the
    // worktree's own workspace (worktree_267.rs), so the nested repository
    // skip is main's case.
    let wt = Project::new("log-wt", Shape::BareWorktree);
    wt.edit(&wt.root, WT_NEW, "new in worktree\n");
    let log = wt.hooks_log();
    let wt_skips = skips_of(&log, WT_NEW);
    f.check(!wt_skips.is_empty(), || {
        format!("263: a skip record for {WT_NEW}: {log:#?}")
    });
    f.check(
        wt_skips.iter().any(|r| !reason(r).is_empty() && !reason(r).contains("ignore")),
        || format!("263: the nested repo skip has its own reason, not the ignore reason: {wt_skips:#?}"),
    );

    let ign_reasons: Vec<String> = ign_skips.iter().map(|r| reason(r)).collect();
    let wt_reasons: Vec<String> = wt_skips.iter().map(|r| reason(r)).collect();
    f.check(
        ign_reasons.is_empty() || wt_reasons.is_empty() || ign_reasons != wt_reasons,
        || format!("263: the two reasons differ: {ign_reasons:?} vs {wt_reasons:?}"),
    );
    f.assert_none();
}

// ── Guards ─────────────────────────────────────────────────────────────

/// Guard: with a worktree present, the main agent's edit to a tracked, not
/// ignored path still seals, and finish commits it.
#[test]
fn g263_a_tracked_path_beside_a_worktree_still_seals_and_commits() {
    for shape in [Shape::BareWorktree, Shape::IgnoredWorktree] {
        let p = Project::new("guard-wt", shape);
        let base = p.head();
        p.edit(&p.root, APP, "one\ntwo\nthree\nmain\n");
        p.stop(&p.root);
        assert!(
            p.sealed(APP),
            "{shape:?}: {APP} sealed; {:#?}",
            p.hooks_log()
        );
        p.done_all_open_specs();
        let out = p.ok(None, &["finish", "-y"]);
        assert!(
            p.committed_since(&base).iter().any(|c| c == APP),
            "{shape:?}: {APP} committed:\n{out}"
        );
        assert_eq!(p.read(APP), "one\ntwo\nthree\nmain\n");
    }
}

/// Guard: a hand seal of a tracked, not ignored path still seals.
#[test]
fn g263_a_hand_seal_of_a_tracked_path_still_seals() {
    let p = Project::new("guard-hand", Shape::Ignored(Source::Gitignore));
    p.ok(
        Some(AGENT),
        &["spec", "add", "--id", "s263", "--title", "app", "--claim"],
    );
    p.write(APP, "one\ntwo\nthree\nhand\n");
    p.ok(
        Some(AGENT),
        &[
            "seal", "-s", "app", "--agent", AGENT, "--spec", "s263", "--paths", APP,
        ],
    );
    assert!(p.sealed(APP));
}

/// Guard (git's rule, finding 210): a file git tracks is not ignored even
/// when a pattern matches it, so it still seals and commits. The rule is
/// "git ignores", not "a pattern matches".
#[test]
fn g263_a_tracked_file_under_an_ignore_pattern_still_seals_and_commits() {
    let p = Project::new("guard-tracked", Shape::Ignored(Source::InfoExclude));
    p.write("notes/keep.txt", "kept\n");
    p.git_ok(&["add", "-f", "notes/keep.txt"]);
    p.git_ok(&["commit", "-q", "--no-verify", "-m", "track keep"]);
    let base = p.head();
    p.edit(&p.root, "notes/keep.txt", "kept\nedited\n");
    p.stop(&p.root);
    assert!(p.sealed("notes/keep.txt"), "{:#?}", p.hooks_log());
    p.done_all_open_specs();
    let out = p.ok(None, &["finish", "-y"]);
    assert!(
        p.committed_since(&base)
            .iter()
            .any(|c| c == "notes/keep.txt"),
        "notes/keep.txt committed:\n{out}"
    );
}
