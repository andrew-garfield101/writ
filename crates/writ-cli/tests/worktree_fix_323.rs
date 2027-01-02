//! Finding 323 (0.4.8 freeze, CC landing the bump on writ's own repo):
//! doctor's `worktree_unsealed` fix named files main does not track
//! (`git -C <wt> checkout main -- .claude CLAUDE.md ...`), so git refused
//! it ("pathspec '.claude' did not match any file(s) known to git"), and
//! its message claimed the worktree "was made before writ's generated
//! files were committed", which was not the reason: main gitignores
//! `.claude/`, so no worktree ever gets the hook settings.
//!
//! The rule: the fix only names what it can act on. When main's
//! `.claude/settings.json` is gitignored, the fix copies it into the
//! worktree and the message says the hook settings are not in git, so
//! each worktree needs its own copy. When main leaves it untracked, the
//! fix commits that one file and checks it out in the worktree. Either
//! way, running the fix from main exits 0 and puts the settings there.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::{json, Value};

const SESSION: &str = "sess-323";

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

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

impl Project {
    /// main/ with a.txt; `.claude/` gitignored on main when `ignore_claude`;
    /// `writ init -y`; every generated file but `CLAUDE.md` (and the
    /// ignored `.claude/`) committed when `commit_generated`; worktree ../wt
    /// on branch b with a.txt edited and no hook run.
    fn new(tag: &str, ignore_claude: bool, commit_generated: bool) -> (Self, PathBuf) {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let raw =
            std::env::temp_dir().join(format!("writ-wt323-{tag}-{}-{nanos}", std::process::id()));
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
        fs::write(p.main.join("a.txt"), "a 1\na 2\n").unwrap();
        if ignore_claude {
            fs::write(p.main.join(".gitignore"), ".claude/\n").unwrap();
        }
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "-m", "base"]);
        p.ok(&p.main, &["init", "-y"]);
        if commit_generated {
            for f in [".gitignore", ".writignore", "AGENTS.md", ".mcp.json"] {
                if p.main.join(f).exists() {
                    p.git(&p.main, &["add", f]);
                }
            }
            p.git(
                &p.main,
                &["commit", "-q", "-m", "writ files, CLAUDE.md kept out"],
            );
        }
        p.git(&p.main, &["worktree", "add", "-q", "../wt", "-b", "b"]);
        let wt = p.base.join("wt");
        assert!(
            !wt.join(".claude/settings.json").exists(),
            "fixture: no hook settings in the worktree"
        );
        fs::write(wt.join("a.txt"), "a 1\na 2 edited in wt\n").unwrap();
        (p, wt)
    }

    fn cmd(&self, program: &str, cwd: &Path) -> Command {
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
        c
    }

    fn ok(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self
            .cmd(self.bin.join("writ").to_str().unwrap(), cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "writ {args:?}: {}", text(&out));
        text(&out)
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.cmd("git", cwd).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The one worktree_unsealed finding.
    fn finding(&self) -> Value {
        let out = self
            .cmd(self.bin.join("writ").to_str().unwrap(), &self.main)
            .args(["doctor", "--format", "json"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("doctor json ({e}):\n{}", text(&out)));
        let found: Vec<Value> = v["findings"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f["check"] == "worktree_unsealed")
            .collect();
        assert_eq!(found.len(), 1, "one worktree_unsealed finding: {v:#}");
        found[0].clone()
    }

    /// The worktree_unsealed findings (zero or one).
    fn findings(&self) -> Vec<Value> {
        let out = self
            .cmd(self.bin.join("writ").to_str().unwrap(), &self.main)
            .args(["doctor", "--format", "json"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        v["findings"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f["check"] == "worktree_unsealed")
            .collect()
    }

    /// An Edit of `rel` in the worktree, then the PostToolUse hooks from
    /// the worktree's own `.claude/settings.json`, fired as Claude Code
    /// fires them (cwd the worktree, `sh -c`, WRIT_BIN unset).
    fn hook_edit(&self, wt: &Path, rel: &str, content: &str) {
        let abs = wt.join(rel);
        fs::write(&abs, content).unwrap();
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(wt.join(".claude/settings.json")).unwrap())
                .unwrap();
        let stdin = json!({
            "session_id": SESSION,
            "cwd": wt.display().to_string(),
            "hook_event_name": "PostToolUse",
            "tool_name": "Edit",
            "tool_use_id": "toolu_323",
            "tool_input": {"file_path": abs.display().to_string(), "old_string": "a", "new_string": "b"},
            "tool_response": {"filePath": abs.display().to_string(), "success": true},
        });
        let mut fired = 0;
        for e in settings["hooks"]["PostToolUse"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let m = e["matcher"].as_str().unwrap_or("");
            let covers = m.is_empty()
                || m == "*"
                || m.trim_matches(|c| c == '^' || c == '$' || c == '(' || c == ')')
                    .split('|')
                    .any(|t| t.trim() == "Edit");
            if !covers {
                continue;
            }
            for h in e["hooks"].as_array().into_iter().flatten() {
                let Some(c) = h["command"].as_str().filter(|c| c.contains("writ")) else {
                    continue;
                };
                let mut child = self
                    .cmd("sh", wt)
                    .env("CLAUDE_PROJECT_DIR", wt)
                    .env("CLAUDE_CODE_SESSION_ID", SESSION)
                    .arg("-c")
                    .arg(c)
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
                fired += 1;
            }
        }
        assert!(
            fired > 0,
            "a writ PostToolUse hook for Edit in the worktree"
        );
    }

    /// Paths sealed by seals made in the worktree `wt` (the seal's signed
    /// origin names it), so init's baseline seal never counts.
    fn worktree_sealed_paths(&self, wt: &str) -> Vec<String> {
        let out = self
            .cmd(self.bin.join("writ").to_str().unwrap(), &self.main)
            .args(["log", "--all", "--format", "json", "--limit", "200"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        v.as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["origin"]["worktree"] == wt)
            .flat_map(|s| s["changes"].as_array().cloned().unwrap_or_default())
            .filter_map(|c| c["path"].as_str().map(str::to_string))
            .collect()
    }

    /// The worktree `id`'s state in `writ status --format json`.
    fn status_state(&self, id: &str) -> Value {
        let out = self
            .cmd(self.bin.join("writ").to_str().unwrap(), &self.main)
            .args(["status", "--format", "json"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        v["worktrees"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|w| w["id"] == id)
            .map(|w| w["state"].clone())
            .unwrap_or(Value::Null)
    }

    /// Paths of every seal in the store.
    #[allow(dead_code)]
    fn sealed_paths(&self) -> Vec<String> {
        let out = self
            .cmd(self.bin.join("writ").to_str().unwrap(), &self.main)
            .args(["log", "--all", "--format", "json", "--limit", "200"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        v.as_array()
            .into_iter()
            .flatten()
            .flat_map(|s| s["changes"].as_array().cloned().unwrap_or_default())
            .filter_map(|c| c["path"].as_str().map(str::to_string))
            .collect()
    }

    /// Run a doctor fix the way a person pastes it, from main's top.
    fn run_fix(&self, fix: &str) -> Output {
        self.cmd("sh", &self.main)
            .arg("-c")
            .arg(fix)
            .output()
            .unwrap()
    }
}

/// Every pathspec after `--` in a `git ... checkout ... -- <paths>` part
/// of `fix` is a file main's git tracks, once the fix has run (a fix may
/// commit a file before checking it out).
fn assert_pathspecs_tracked(p: &Project, fix: &str) -> usize {
    let tracked = p.git(&p.main, &["ls-files"]);
    let mut checkouts = 0;
    for part in fix
        .split(|c| c == ';' || c == '\n')
        .flat_map(|x| x.split("&&"))
    {
        let part = part.trim();
        if !part.starts_with("git ") || !part.contains(" checkout ") {
            continue;
        }
        let Some((_, paths)) = part.split_once(" -- ") else {
            continue;
        };
        checkouts += 1;
        for path in paths.split_whitespace() {
            let path = path.trim_matches('\'');
            assert!(
                tracked.lines().any(|l| l == path),
                "323: the fix checks out {path:?}, which main does not track:\n{fix}\ntracked:\n{tracked}"
            );
        }
    }
    checkouts
}

/// The finding's message stays short: the count and the settings file, no
/// list of writ's generated files (Bri's rerun: 54 paths, about 3 KB).
fn assert_short(msg: &str) {
    let other_claude = msg
        .match_indices(".claude/")
        .any(|(i, _)| !msg[i..].starts_with(".claude/settings.json"));
    assert!(
        !other_claude,
        "323: no .claude/ path but settings.json in the message: {msg}"
    );
    assert!(
        msg.len() < 500,
        "323: the message stays within about three lines ({} chars): {msg}",
        msg.len()
    );
}

/// After the fix: doctor may still name the worktree (its a.txt edit is
/// still unsealed), but with the same count, no no-hook reason and no fix
/// to paste again; the settings file never counts as a change.
fn assert_fixed_once(p: &Project, count: usize) {
    let after = p.findings();
    assert!(after.len() <= 1, "323: at most one finding: {after:#?}");
    if let Some(f) = after.first() {
        let msg = f["message"].as_str().unwrap_or_default();
        assert!(
            msg.contains(&format!("has {count} unsealed change(s)")),
            "323: the count stays {count} (settings.json is not a change): {msg}"
        );
        assert!(
            !msg.contains("hook settings") && !msg.contains("no writ hook"),
            "323: no no-hook reason once the settings are there: {msg}"
        );
        let fix = f["fix_command"].as_str().unwrap_or_default();
        assert!(
            !fix.contains("settings.json"),
            "323: no settings fix to paste a second time: {fix}"
        );
        assert_short(msg);
    }
}

#[test]
fn f323_ignored_hook_settings_are_copied_and_the_fix_runs() {
    let (p, wt) = Project::new("ignored", true, true);
    let f = p.finding();
    let fix = f["fix_command"].as_str().unwrap_or_default().to_string();
    let msg = f["message"].as_str().unwrap_or_default().to_string();
    assert!(!fix.is_empty(), "323: a fix to paste: {f:#}");
    assert!(
        !msg.contains("made before"),
        "323: the message does not claim when the worktree was made: {msg}"
    );
    let low = msg.to_lowercase();
    assert!(
        low.contains("not in git") && low.contains("each worktree"),
        "323: the message says the hook settings are not in git, so each worktree needs a copy: {msg}"
    );
    assert_eq!(f["anyone_may_fix"], false, "{f:#}");
    let out = p.run_fix(&fix);
    assert!(
        out.status.success(),
        "323: the fix runs as pasted:\n{fix}\n{}",
        text(&out)
    );
    assert!(
        wt.join(".claude/settings.json").is_file(),
        "323: the fix puts the hook settings in the worktree"
    );
    assert!(
        !p.git(&p.main, &["ls-files", "CLAUDE.md"])
            .contains("CLAUDE.md"),
        "323: the fix never commits CLAUDE.md, which main keeps out of git"
    );
    assert_short(&msg);
    assert_fixed_once(&p, 1);
    // End to end: the copied, git-ignored settings make the hook run there.
    p.hook_edit(&wt, "a.txt", "a 1\na 2 edited in wt, hook on\n");
    assert!(
        p.worktree_sealed_paths("wt").iter().any(|x| x == "a.txt"),
        "323: after the fix, an Edit in the worktree is sealed by its hook (a seal whose origin is wt)"
    );
}

#[test]
fn f323_untracked_hook_settings_are_committed_and_checked_out() {
    let (p, wt) = Project::new("untracked", false, false);
    let f = p.finding();
    let fix = f["fix_command"].as_str().unwrap_or_default().to_string();
    assert!(!fix.is_empty(), "a fix to paste: {f:#}");
    assert_short(f["message"].as_str().unwrap_or_default());
    // Work the user has staged on main must not ride in the fix's commit.
    fs::write(p.main.join("a.txt"), "a 1\na 2 staged on main\n").unwrap();
    p.git(&p.main, &["add", "a.txt"]);
    let out = p.run_fix(&fix);
    assert!(
        out.status.success(),
        "323: the fix runs as pasted:\n{fix}\n{}",
        text(&out)
    );
    assert!(
        wt.join(".claude/settings.json").is_file(),
        "323: the fix puts the hook settings in the worktree"
    );
    assert!(
        assert_pathspecs_tracked(&p, &fix) >= 1,
        "323: the fix checks the settings out in the worktree: {fix}"
    );
    let committed = p.git(&p.main, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(
        committed.trim(),
        ".claude/settings.json",
        "323: the fix commits only the settings file"
    );
    let staged = p.git(&p.main, &["diff", "--cached", "--name-only"]);
    assert!(
        staged.lines().any(|l| l == "a.txt"),
        "323: the user's staged a.txt is still staged and uncommitted: {staged:?}"
    );
    assert_fixed_once(&p, 1);
}

/// Finding 326's rule on the status side: a worktree file whose bytes
/// equal main's committed content (taken from main by hand, or by a merge
/// not yet committed there) is listed by git as changed but holds nothing
/// of the worktree's own, so it is not an unsealed change and raises no
/// worktree_unsealed finding on its own.
#[test]
fn f323_a_file_equal_to_mains_commit_is_not_an_unsealed_change() {
    let (p, wt) = Project::new("equal-main", true, true);
    // Hook settings in place (as the fix would), so only a.txt is in play.
    fs::create_dir_all(wt.join(".claude")).unwrap();
    fs::copy(
        p.main.join(".claude/settings.json"),
        wt.join(".claude/settings.json"),
    )
    .unwrap();
    // Main commits a new a.txt; the worktree takes exactly that content.
    fs::write(p.main.join("a.txt"), "a 1\na 2 from main\n").unwrap();
    p.git(&p.main, &["add", "a.txt"]);
    p.git(&p.main, &["commit", "-q", "-m", "a on main"]);
    fs::write(wt.join("a.txt"), "a 1\na 2 from main\n").unwrap();
    assert!(
        p.git(&wt, &["status", "--porcelain"]).contains("a.txt"),
        "fixture: git lists the worktree's a.txt as changed"
    );
    assert!(
        p.findings().is_empty(),
        "326: a file identical to main's commit raises no worktree_unsealed: {:#?}",
        p.findings()
    );
    assert_ne!(
        p.status_state("wt")["kind"],
        "unsealed",
        "326: status does not read the worktree as unsealed either"
    );
}

#[test]
fn f323_tracked_hook_settings_are_checked_out() {
    let (p, wt) = Project::new("tracked", false, true);
    p.git(&p.main, &["add", ".claude/settings.json"]);
    p.git(&p.main, &["commit", "-q", "-m", "hook settings"]);
    let f = p.finding();
    let fix = f["fix_command"].as_str().unwrap_or_default().to_string();
    let out = p.run_fix(&fix);
    assert!(
        out.status.success(),
        "323: the fix runs as pasted:\n{fix}\n{}",
        text(&out)
    );
    assert!(wt.join(".claude/settings.json").is_file());
    assert!(
        assert_pathspecs_tracked(&p, &fix) >= 1,
        "323: a checkout part was parsed: {fix}"
    );
    assert_fixed_once(&p, 1);
}
