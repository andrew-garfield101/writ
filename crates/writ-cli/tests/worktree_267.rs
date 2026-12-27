//! Sprint 12 item 1 (findings 267, 268): a git worktree is a writ checkout
//! without a second init. Assertions written before the code (retro rule 1);
//! failing tests are `#[ignore]`d with 267 or 268.
//!
//! Today (0.4.7, 0db5ccc): the CLI opens `.writ` in its cwd only (268), so
//! inside a `git worktree add` checkout, and in any subdirectory, every
//! command says "not a writ repository" and the hint makes a second store
//! (267). The hook walks cwd's ancestors instead; since 0.4.7 item 19 (263)
//! it skips a path inside a nested repo rather than sealing it into main.
//!
//! The design (Haris, sprint-12-inputs/haris-worktree-convergence-design.md
//! sections 1 and 5, rulings 2026-12-23): one discovery rule for CLI and
//! hook. `WRIT_DIR` wins; else the first directory up from cwd holding
//! `.writ` or `.git`; a `.git` file leads through `commondir` to the main
//! checkout, whose `.writ` is the store. Paths are relative to the worktree.
//! Seals made in a worktree record its git worktree id, branch and base
//! commit (signed `origin`); `init` inside a worktree refuses a second store
//! and names main's. Main never lists a nested worktree's checkout as its
//! own work (266).
//!
//! Fixtures follow Djo's I2 scripts (evidence/0.4.8-worktrees/): a sibling
//! worktree `../wt-one` on branch `feat-x` (git worktree id `wt-one`), and
//! the Claude Code layout `.claude/worktrees/x` on branch `worktree-x`,
//! locked. Hook firings use the commands `writ init -y` registers (the
//! one line resolver form), `sh -c`, the documented stdin, with the cwd a
//! subagent in that worktree has (I1 survey: process and stdin cwd are the
//! worktree).
//!
//! Open for CC (not asserted): from a subdirectory, whether `--paths` is
//! relative to cwd (git's rule) or to the checkout top. These tests pass
//! paths relative to the checkout top only from the top itself, and from a
//! subdirectory pass a path relative to cwd that is also checked against
//! the recorded `sub/...` path.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::{json, Value};

const AGENT: &str = "alpha";
const SESSION: &str = "sess-267";
/// The sibling worktree: directory name (git's worktree id) and branch.
const SIB_DIR: &str = "wt-one";
const SIB_BRANCH: &str = "feat-x";
/// The Claude Code layout.
const CC_WT: &str = ".claude/worktrees/x";
const CC_BRANCH: &str = "worktree-x";

struct Project {
    /// The base directory: `main/`, `wt-one/`, `home/`, `bin/` under it.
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
    /// A git repo `main/` with `f.txt` and `sub/g.txt`, `writ init -y`,
    /// the init files committed. No worktree yet.
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("writ-wt267-{tag}-{}-{nanos}", std::process::id()));
        let (main, home, bin) = (base.join("main"), base.join("home"), base.join("bin"));
        for d in [&main, &home, &bin] {
            fs::create_dir_all(d).unwrap();
        }
        // Canonical, so paths compare equal to what git and writ print.
        let base = base.canonicalize().unwrap();
        let (main, home, bin) = (base.join("main"), base.join("home"), base.join("bin"));
        #[cfg(unix)]
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_writ"), bin.join("writ")).unwrap();
        let p = Self {
            base,
            main,
            home,
            bin,
        };
        p.git(&p.main, &["init", "-q", "-b", "main"]);
        p.git(&p.main, &["config", "user.name", "fixture"]);
        p.git(
            &p.main,
            &["config", "user.email", "fixture@example.invalid"],
        );
        write(&p.main.join("f.txt"), "one\ntwo\nthree\n");
        write(&p.main.join("sub/g.txt"), "g one\ng two\n");
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "-m", "base"]);
        p.ok(&p.main, &["init", "-y"]);
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "--no-verify", "-m", "writ init"]);
        p
    }

    /// `git worktree add ../wt-one -b feat-x`; returns its top.
    fn sibling(&self) -> PathBuf {
        self.git(
            &self.main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                SIB_BRANCH,
                &format!("../{SIB_DIR}"),
            ],
        );
        self.base.join(SIB_DIR)
    }

    /// The Claude Code layout: `.claude/worktrees/x`, branch worktree-x,
    /// locked; returns its top.
    fn claude_layout(&self) -> PathBuf {
        self.git(
            &self.main,
            &["worktree", "add", "-q", "-b", CC_BRANCH, CC_WT, "HEAD"],
        );
        self.git(&self.main, &["worktree", "lock", CC_WT]);
        self.main.join(CC_WT)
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
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .env("WRIT_AGENT_ID", AGENT)
            .stdin(Stdio::null());
        c
    }

    fn writ(&self, cwd: &Path, args: &[&str]) -> Output {
        self.writ_env(cwd, args, &[])
    }

    fn writ_env(&self, cwd: &Path, args: &[&str], env: &[(&str, &Path)]) -> Output {
        let mut c = self.cmd(self.bin.join("writ").to_str().unwrap(), cwd);
        for (k, v) in env {
            c.env(k, v);
        }
        c.args(args).output().unwrap()
    }

    fn ok(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.writ(cwd, args);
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
        let out = self.cmd("git", cwd).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Every seal in main's store (`writ log --all --format json` in main).
    fn seals(&self) -> Vec<Value> {
        let out = self.writ(
            &self.main,
            &["log", "--all", "--format", "json", "--limit", "500"],
        );
        serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    /// Paths recorded by agent seals in main's store (the baseline import
    /// excluded), sorted.
    fn sealed_paths(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .seals()
            .iter()
            .filter(|s| s["agent"]["id"] != "writ-bridge")
            .flat_map(|s| s["changes"].as_array().cloned().unwrap_or_default())
            .filter_map(|c| c["path"].as_str().map(str::to_string))
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// The `.writ` stores under main and the sibling worktree: only main's.
    /// A second store is the 267 failure.
    fn stores(&self) -> Vec<PathBuf> {
        let mut out = vec![];
        // `home/.writ` is the user's config directory, not a store.
        let mut stack = vec![self.main.clone(), self.base.join(SIB_DIR)];
        while let Some(d) = stack.pop() {
            let Ok(rd) = fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if !p.is_dir() || p.file_name().is_some_and(|n| n == ".git") {
                    continue;
                }
                if p.file_name().is_some_and(|n| n == ".writ") {
                    out.push(p);
                } else {
                    stack.push(p);
                }
            }
        }
        out.sort();
        out
    }

    /// Spec `s267` added and claimed from `cwd`.
    fn spec(&self, cwd: &Path) {
        self.ok(
            cwd,
            &[
                "spec",
                "add",
                "--id",
                "s267",
                "--title",
                "worktree work",
                "--claim",
            ],
        );
    }

    fn hook_commands(&self, event: &str, tool: &str) -> Vec<String> {
        let s: Value = serde_json::from_str(
            &fs::read_to_string(self.main.join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        let mut out = vec![];
        for e in s["hooks"][event].as_array().into_iter().flatten() {
            let m = e.get("matcher").and_then(Value::as_str).unwrap_or("");
            if !m.split('|').any(|t| t.trim() == tool) {
                continue;
            }
            for h in e["hooks"].as_array().into_iter().flatten() {
                if let Some(c) = h["command"].as_str().filter(|c| c.contains("writ")) {
                    out.push(c.to_string());
                }
            }
        }
        assert!(!out.is_empty(), "no writ hook on {event} {tool}");
        out
    }

    /// A subagent's Edit of `rel` inside the worktree at `wt`: the file is
    /// written, then every PostToolUse Edit hook fires with process and
    /// stdin cwd at `wt`, carrying `agent_id` and `agent_type`.
    fn hook_edit(&self, wt: &Path, rel: &str, content: &str) {
        let abs = wt.join(rel);
        write(&abs, content);
        let stdin = json!({
            "session_id": SESSION,
            "transcript_path": format!("/tmp/claude-fixture/{SESSION}.jsonl"),
            "cwd": wt.display().to_string(),
            "permission_mode": "bypassPermissions",
            "hook_event_name": "PostToolUse",
            "tool_name": "Edit",
            "tool_use_id": "toolu_267",
            "tool_input": {"file_path": abs.display().to_string(), "old_string": "a", "new_string": "b"},
            "tool_response": {"filePath": abs.display().to_string(), "success": true},
            "agent_id": "a2672672672672670",
            "agent_type": "general-purpose",
        });
        for c in self.hook_commands("PostToolUse", "Edit") {
            let mut child = self
                .cmd("sh", wt)
                .env("CLAUDE_PROJECT_DIR", &self.main)
                .env("CLAUDE_CODE_SESSION_ID", SESSION)
                .env_remove("WRIT_AGENT_ID")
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
        }
    }

    fn hooks_log(&self) -> String {
        fs::read_to_string(self.main.join(".writ/hooks.log")).unwrap_or_default()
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

/// Every string value anywhere inside `v`.
fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(m) => m.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

/// Collects failures so one test reports every command it checks.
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

/// status, doctor and log run in `cwd` find main's store: each exits 0 and
/// none says "not a writ repository".
fn read_commands_find_main(p: &Project, cwd: &Path, f: &mut Failures, what: &str) {
    for args in [
        &["status", "--format", "json"][..],
        &["doctor"],
        &["log", "--all"],
    ] {
        let out = p.writ(cwd, args);
        let t = text(&out);
        f.check(
            out.status.success() && !t.contains("not a writ repository"),
            || {
                format!(
                    "{what}: `writ {}` finds main's store ({:?}):\n{t}",
                    args.join(" "),
                    out.status.code()
                )
            },
        );
    }
}

/// A seal in `cwd` of `arg` lands in main's store as `recorded`, and no
/// second store appears.
fn seal_lands_in_main(
    p: &Project,
    cwd: &Path,
    arg: &str,
    recorded: &str,
    f: &mut Failures,
    what: &str,
) {
    let out = p.writ(
        cwd,
        &[
            "seal", "-s", "wt work", "--agent", AGENT, "--spec", "s267", "--paths", arg,
        ],
    );
    f.check(out.status.success(), || {
        format!(
            "{what}: `writ seal --paths {arg}` succeeds ({:?}):\n{}",
            out.status.code(),
            text(&out)
        )
    });
    let sealed = p.sealed_paths();
    f.check(sealed.iter().any(|s| s == recorded), || {
        format!("{what}: main's store records the seal as {recorded:?}; sealed paths {sealed:?}")
    });
    f.check(
        !sealed
            .iter()
            .any(|s| s.contains(SIB_DIR) || s.starts_with(".claude/worktrees")),
        || format!("{what}: no sealed path carries the worktree's location; sealed {sealed:?}"),
    );
    let stores = p.stores();
    f.check(stores == vec![p.main.join(".writ")], || {
        format!("{what}: one store, main's; found {stores:?}")
    });
}

// ── A sibling worktree (267) ───────────────────────────────────────────

#[test]
#[ignore = "finding 267: status, doctor and log in a sibling worktree say not a writ repository (sprint 12 item 1, Amis)"]
fn status_doctor_and_log_in_a_sibling_worktree_find_mains_store() {
    let p = Project::new("sib-read");
    let wt = p.sibling();
    let mut f = Failures::default();
    read_commands_find_main(&p, &wt, &mut f, "sibling worktree top");
    f.assert_none();
}

#[test]
#[ignore = "finding 267: seal --paths in a sibling worktree fails (sprint 12 item 1, Amis)"]
fn seal_in_a_sibling_worktree_lands_in_mains_store_under_the_worktree_path() {
    let p = Project::new("sib-seal");
    let wt = p.sibling();
    let mut f = Failures::default();
    let out = p.writ(
        &wt,
        &[
            "spec",
            "add",
            "--id",
            "s267",
            "--title",
            "worktree work",
            "--claim",
        ],
    );
    f.check(out.status.success(), || {
        format!("spec add in the worktree:\n{}", text(&out))
    });
    write(&wt.join("f.txt"), "one\ntwo\nthree\nfour in the worktree\n");
    seal_lands_in_main(&p, &wt, "f.txt", "f.txt", &mut f, "sibling worktree top");
    f.assert_none();
}

// ── Subdirectories (268) ───────────────────────────────────────────────

#[test]
#[ignore = "finding 268: status, doctor and log from a subdirectory of main say not a writ repository (sprint 12 item 1, Amis)"]
fn commands_in_a_subdirectory_of_main_find_the_store() {
    let p = Project::new("main-sub");
    let mut f = Failures::default();
    let sub = p.main.join("sub");
    read_commands_find_main(&p, &sub, &mut f, "main/sub");
    p.spec(&p.main);
    write(&sub.join("g.txt"), "g one\ng two\ng three from main/sub\n");
    seal_lands_in_main(&p, &sub, "g.txt", "sub/g.txt", &mut f, "main/sub");
    f.assert_none();
}

#[test]
#[ignore = "findings 267, 268: commands from a subdirectory of a sibling worktree fail (sprint 12 item 1, Amis)"]
fn commands_in_a_subdirectory_of_a_sibling_worktree_find_mains_store() {
    let p = Project::new("sib-sub");
    let wt = p.sibling();
    let mut f = Failures::default();
    let sub = wt.join("sub");
    read_commands_find_main(&p, &sub, &mut f, "wt-one/sub");
    p.spec(&p.main);
    write(
        &sub.join("g.txt"),
        "g one\ng two\ng three from wt-one/sub\n",
    );
    seal_lands_in_main(&p, &sub, "g.txt", "sub/g.txt", &mut f, "wt-one/sub");
    f.assert_none();
}

// ── The Claude Code layout (267, 268) ──────────────────────────────────

#[test]
#[ignore = "findings 267, 268: commands in .claude/worktrees/x say not a writ repository (sprint 12 item 1, Amis)"]
fn commands_in_a_claude_code_layout_worktree_find_mains_store_with_worktree_paths() {
    let p = Project::new("cc-cli");
    let wt = p.claude_layout();
    let mut f = Failures::default();
    read_commands_find_main(&p, &wt, &mut f, ".claude/worktrees/x");
    read_commands_find_main(&p, &wt.join("sub"), &mut f, ".claude/worktrees/x/sub");
    p.spec(&p.main);
    write(&wt.join("f.txt"), "one\ntwo\nthree\nfour in x\n");
    seal_lands_in_main(&p, &wt, "f.txt", "f.txt", &mut f, ".claude/worktrees/x");
    f.assert_none();
}

// ── WRIT_DIR ───────────────────────────────────────────────────────────

/// `WRIT_DIR` names another repository's store; run in main, the commands
/// read that store, not main's.
#[test]
#[ignore = "finding 268: WRIT_DIR is not read (sprint 12 item 1, Amis)"]
fn writ_dir_names_the_store_over_discovery() {
    let p = Project::new("writ-dir");
    let other = Project::new("writ-dir-other");
    other.spec(&other.main);
    write(
        &other.main.join("f.txt"),
        "one\ntwo\nthree\nonly in other\n",
    );
    other.ok(
        &other.main,
        &[
            "seal", "-s", "other", "--agent", AGENT, "--spec", "s267", "--paths", "f.txt",
        ],
    );
    let theirs: Vec<String> = other
        .seals()
        .iter()
        .filter_map(|s| s["id"].as_str().map(str::to_string))
        .collect();
    let store = other.main.join(".writ");
    let out = p.writ_env(
        &p.main,
        &["log", "--all", "--format", "json", "--limit", "500"],
        &[("WRIT_DIR", &store)],
    );
    let got: Vec<String> = serde_json::from_slice::<Value>(&out.stdout)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|s| s["id"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        got,
        theirs,
        "268: with WRIT_DIR={} the log is that store's:\n{}",
        store.display(),
        text(&out)
    );
}

// ── init inside a worktree ─────────────────────────────────────────────

#[test]
#[ignore = "finding 267: writ init inside a worktree makes a second store (sprint 12 item 1, Amis)"]
fn init_inside_a_worktree_refuses_a_second_store_and_names_mains() {
    let p = Project::new("init-wt");
    let mut f = Failures::default();
    for wt in [p.sibling(), p.claude_layout()] {
        let before = p.git(
            &wt,
            &[
                "status",
                "--porcelain",
                "--ignored",
                "--untracked-files=all",
            ],
        );
        let out = p.writ(&wt, &["init", "-y"]);
        let t = text(&out);
        let where_ = wt.display().to_string();
        f.check(out.status.code() == Some(1), || {
            format!("267 {where_}: init exits 1 ({:?}):\n{t}", out.status.code())
        });
        f.check(
            t.contains(&p.main.join(".writ").display().to_string()),
            || {
                format!(
                    "267 {where_}: the message names main's store {}:\n{t}",
                    p.main.join(".writ").display()
                )
            },
        );
        let after = p.git(
            &wt,
            &[
                "status",
                "--porcelain",
                "--ignored",
                "--untracked-files=all",
            ],
        );
        f.check(before == after && !wt.join(".writ").exists(), || {
            format!("267 {where_}: init writes nothing\n--- before\n{before}--- after\n{after}")
        });
    }
    f.check(p.stores() == vec![p.main.join(".writ")], || {
        format!("267: one store, main's; found {:?}", p.stores())
    });
    f.assert_none();
}

// ── What a worktree seal records ───────────────────────────────────────

/// `writ show --format json` of a seal made in the sibling worktree carries
/// its git worktree id (`wt-one`), its branch (`feat-x`) and its base commit
/// (the worktree HEAD when it sealed). Field names are Amis's; the values
/// are asserted anywhere in the record.
#[test]
#[ignore = "finding 267: a worktree seal records no worktree, branch or base commit (sprint 12 item 1, Amis)"]
fn a_worktree_seal_records_the_worktree_id_branch_and_base_commit() {
    let p = Project::new("origin");
    let wt = p.sibling();
    let head = p.git(&wt, &["rev-parse", "HEAD"]).trim().to_string();
    p.spec(&p.main);
    write(&wt.join("f.txt"), "one\ntwo\nthree\nfour in the worktree\n");
    let sealed = p.writ(
        &wt,
        &[
            "seal", "-s", "wt work", "--agent", AGENT, "--spec", "s267", "--paths", "f.txt",
        ],
    );
    assert!(
        sealed.status.success(),
        "fixture: the worktree seal succeeds:\n{}",
        text(&sealed)
    );
    let seal = p
        .seals()
        .into_iter()
        .find(|s| s["spec_id"] == "s267")
        .expect("the seal is in main's store");
    let id = seal["id"].as_str().unwrap().to_string();
    let out = p.writ(&p.main, &["show", &id, "--format", "json"]);
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("show --format json ({e}):\n{}", text(&out)));
    let mut all = vec![];
    strings(&v, &mut all);
    let mut f = Failures::default();
    f.check(
        all.iter()
            .any(|s| s == SIB_DIR || s == &format!("wt-{SIB_DIR}")),
        || format!("267: the worktree id {SIB_DIR} is recorded: {v:#}"),
    );
    f.check(
        all.iter()
            .any(|s| s == SIB_BRANCH || s == &format!("refs/heads/{SIB_BRANCH}")),
        || format!("267: the branch {SIB_BRANCH} is recorded: {v:#}"),
    );
    f.check(
        all.iter()
            .any(|s| s.len() >= 7 && head.starts_with(s.as_str())),
        || format!("267: the base commit {head} is recorded: {v:#}"),
    );
    f.assert_none();
}

// ── The hook ───────────────────────────────────────────────────────────

/// A subagent's Edit inside the Claude Code layout worktree: the hook seals
/// it into main's store under the worktree relative path (`f.txt`), never
/// under `.claude/worktrees/x/...`.
#[test]
#[ignore = "finding 267: the hook skips a worktree edit instead of sealing it under the worktree path (sprint 12 item 1, Amis)"]
fn the_hook_seals_a_claude_code_layout_worktree_edit_under_the_worktree_path() {
    let p = Project::new("hook-cc");
    let wt = p.claude_layout();
    p.hook_edit(&wt, "f.txt", "one\ntwo\nthree\nfour from the subagent\n");
    let sealed = p.sealed_paths();
    assert!(
        sealed.iter().any(|s| s == "f.txt") && !sealed.iter().any(|s| s.starts_with(".claude/")),
        "267: the edit is sealed as f.txt in main's store; sealed {sealed:?}\nhooks.log:\n{}",
        p.hooks_log()
    );
}

/// The same from a sibling worktree: today the hook finds no store there.
#[test]
#[ignore = "finding 267: the hook in a sibling worktree records nothing (sprint 12 item 1, Amis)"]
fn the_hook_seals_a_sibling_worktree_edit_into_mains_store() {
    let p = Project::new("hook-sib");
    let wt = p.sibling();
    p.hook_edit(&wt, "f.txt", "one\ntwo\nthree\nfour from the subagent\n");
    let sealed = p.sealed_paths();
    assert!(
        sealed.iter().any(|s| s == "f.txt") && !sealed.iter().any(|s| s.contains(SIB_DIR)),
        "267: the edit is sealed as f.txt in main's store; sealed {sealed:?}\nhooks.log:\n{}",
        p.hooks_log()
    );
    assert_eq!(
        p.stores(),
        vec![p.main.join(".writ")],
        "267: no second store"
    );
}

// ── Main does not list a nested worktree as its own work (266) ─────────

#[test]
fn main_status_does_not_list_a_nested_worktrees_checkout_as_pending() {
    let p = Project::new("status-266");
    let wt = p.claude_layout();
    write(&wt.join("f.txt"), "one\ntwo\nthree\nfour in x\n");
    write(&wt.join("new.txt"), "new in x\n");
    let json = text(&p.writ(&p.main, &["status", "--format", "json"]));
    let human = p.ok(&p.main, &["status", "--format", "human"]);
    assert!(
        !json.contains(".claude/worktrees") && !human.contains(".claude/worktrees"),
        "266: main's status lists nothing under {CC_WT}\n--- json\n{json}\n--- human\n{human}"
    );
}

// ── Guards (pass on 0db5ccc) ───────────────────────────────────────────

/// Guard: a plain checkout is unchanged: status, doctor and log at main's
/// top work; a seal records the path as given, in main's store.
#[test]
fn guard_a_plain_checkout_is_unchanged() {
    let p = Project::new("plain");
    let mut f = Failures::default();
    read_commands_find_main(&p, &p.main, &mut f, "main top");
    p.spec(&p.main);
    write(&p.main.join("f.txt"), "one\ntwo\nthree\nfour in main\n");
    seal_lands_in_main(&p, &p.main, "f.txt", "f.txt", &mut f, "main top");
    f.assert_none();
}

/// Guard (263, 0.4.7 item 19): a hook firing from main's top for a path
/// inside a nested worktree does not seal it into main's store.
#[test]
fn guard_main_never_seals_a_path_inside_a_nested_worktree() {
    let p = Project::new("guard-263");
    let wt = p.claude_layout();
    // The firing comes from main's top (a main agent editing into the
    // nested checkout), not from a subagent in the worktree.
    p.hook_edit(
        &p.main,
        &format!("{CC_WT}/f.txt"),
        "one\ntwo\nthree\nfour via main\n",
    );
    let sealed = p.sealed_paths();
    assert!(
        !sealed.iter().any(|s| s.starts_with(".claude/")),
        "263: nothing under {CC_WT} is sealed from main; sealed {sealed:?}\nhooks.log:\n{}",
        p.hooks_log()
    );
    let _ = wt;
}
