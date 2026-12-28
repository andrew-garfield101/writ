//! Sprint 12 item 3: the hook attributes by cwd inside a worktree, by the
//! exact Pre to PostToolUse span in a shared tree, routes a worktree seal
//! to the spec claimed there, keeps a backgrounded Bash window open (279),
//! and every sealed or asked record says which rule decided (`by`).
//! Assertions written before the code (retro rule 1); failing tests are
//! `#[ignore]`d with "item 3".
//!
//! Rules (Amis's plan, approved by CC 2026-12-27):
//! 1. In a linked worktree the hook seals to the firing identity's own open
//!    claim whose spec workspace is that worktree; else to the one open spec
//!    claimed there by anyone (the seal's agent stays the firer, hooks.log
//!    `by: spec_workspace` naming the holder); else an auto spec, with a
//!    hooks.log line. Two or more foreign open specs there: an auto spec, no
//!    guess. Never applies in the main checkout.
//! 2. A write inside a worktree is attributed by cwd to the identity firing
//!    there (`by: cwd`); windows from other checkouts never compete.
//! 3. Shared tree: exactly one identity's Pre to PostToolUse span covers the
//!    write, no grace (`by: exact_window`); 254's 5 s ask, `command_text`
//!    and `window_only` stay.
//! 4. 279: a Bash PostToolUse with `tool_input.run_in_background` or
//!    `tool_response.backgroundTaskId` keeps its window open until that
//!    identity's Stop or SessionEnd, or a named 30 minute stale constant,
//!    the stale close visible in hooks.log; a path an identity sealed is not
//!    drained by it on a change no own window covers (the CHANGELOG.md
//!    shape).
//! 5. Every sealed or asked record names its `by`, one of: cwd,
//!    exact_window, command_text, window_only, edit_tool, spec_workspace,
//!    drain (a Stop or SessionEnd drain of the identity's own open window;
//!    CC ruling: `window` is not a value).
//!
//! Payloads are the shapes the I1 survey captured on Claude Code 2.1.304
//! (TEAM_WRIT_DOCS/evidence/0.4.8-hooks/): tool hooks inside a subagent carry
//! `agent_id` (17 characters) and `agent_type`, and `cwd` is the subagent's
//! worktree; a backgrounded Bash call's PostToolUse fires at launch with
//! `tool_response.backgroundTaskId` and empty stdout. Hooks are fired the
//! way Claude Code fires them: the commands `writ init -y` registers, `sh
//! -c`, process and stdin cwd at the firing checkout.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

/// The seven `by` values (CC ruling 2026-12-27): the six plus `drain`, a Stop
/// or SessionEnd drain of the identity's own open window.
const BY: [&str; 7] = [
    "cwd",
    "exact_window",
    "command_text",
    "window_only",
    "edit_tool",
    "spec_workspace",
    "drain",
];

/// A firing identity: the main agent of a session (`WRIT_AGENT_ID` and
/// `CLAUDE_CODE_SESSION_ID`), or a subagent of it (`agent_id` in stdin).
#[derive(Clone, Copy)]
struct Who<'a> {
    agent: &'a str,
    session: &'a str,
    agent_id: Option<&'a str>,
}

const ALPHA: Who = Who {
    agent: "alpha",
    session: "sess-alpha",
    agent_id: None,
};
const BRAVO: Who = Who {
    agent: "bravo",
    session: "sess-bravo",
    agent_id: None,
};
const CHARLIE: Who = Who {
    agent: "charlie",
    session: "sess-charlie",
    agent_id: None,
};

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

fn numbered(n: usize, edits: &[(usize, &str)]) -> String {
    (1..=n)
        .map(|i| match edits.iter().find(|(k, _)| *k == i) {
            Some((_, s)) => format!("{s}\n"),
            None => format!("line {i}\n"),
        })
        .collect()
}

impl Project {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let raw =
            std::env::temp_dir().join(format!("writ-attr3-{tag}-{}-{nanos}", std::process::id()));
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
        for f in ["a.txt", "b.txt", "CHANGELOG.md"] {
            write(&p.main.join(f), &numbered(20, &[]));
        }
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "-m", "base"]);
        p.ok(&p.main, None, &["init", "-y"]);
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "--no-verify", "-m", "writ init"]);
        p
    }

    fn sibling(&self, id: &str) -> PathBuf {
        self.git(
            &self.main,
            &["worktree", "add", "-q", "-b", id, &format!("../{id}")],
        );
        self.base.join(id)
    }

    /// Claude Code's subagent layout `.claude/worktrees/agent-<agent_id>`.
    fn agent_worktree(&self, agent_id: &str) -> PathBuf {
        let rel = format!(".claude/worktrees/agent-{agent_id}");
        self.git(
            &self.main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &format!("worktree-agent-{agent_id}"),
                &rel,
                "HEAD",
            ],
        );
        self.main.join(rel)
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
            "writ {args:?} in {} as {agent:?} failed ({:?}):\n{}",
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

    /// `who` opens and claims spec `id` from `cwd` (so a spec claimed inside
    /// a worktree belongs to that worktree).
    fn claim(&self, cwd: &Path, who: &str, id: &str) {
        self.ok(
            cwd,
            Some(who),
            &["spec", "add", "--id", id, "--title", id, "--claim"],
        );
    }

    fn hook_commands(&self, event: &str, tool: Option<&str>) -> Vec<String> {
        let s: Value = serde_json::from_str(
            &fs::read_to_string(self.main.join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        let mut out = vec![];
        for e in s["hooks"][event].as_array().into_iter().flatten() {
            if let Some(t) = tool {
                let m = e.get("matcher").and_then(Value::as_str).unwrap_or("");
                if !(m.is_empty() || m == "*" || m.split('|').any(|x| x.trim() == t)) {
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

    /// Fire every writ hook on `event` as `who`, from `cwd` (process and
    /// stdin), with the documented stdin plus `extra`.
    fn fire(&self, who: Who, cwd: &Path, event: &str, tool: Option<&str>, extra: Value) {
        let mut stdin = json!({
            "session_id": who.session,
            "transcript_path": format!("/tmp/claude-fixture/{}.jsonl", who.session),
            "cwd": cwd.display().to_string(),
            "permission_mode": "bypassPermissions",
            "hook_event_name": event,
        });
        if let Some(id) = who.agent_id {
            stdin["agent_id"] = json!(id);
            stdin["agent_type"] = json!("general-purpose");
        }
        if let (Some(m), Some(x)) = (stdin.as_object_mut(), extra.as_object()) {
            for (k, v) in x {
                m.insert(k.clone(), v.clone());
            }
        }
        for c in self.hook_commands(event, tool) {
            let mut child = self
                .cmd("sh", cwd, Some(who.agent))
                .env("CLAUDE_PROJECT_DIR", &self.main)
                .env("CLAUDE_CODE_SESSION_ID", who.session)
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

    /// An Edit tool call on `cwd/rel`: the file is written, then PostToolUse.
    fn edit(&self, who: Who, cwd: &Path, rel: &str, content: &str) {
        let abs = cwd.join(rel);
        write(&abs, content);
        self.fire(
            who,
            cwd,
            "PostToolUse",
            Some("Edit"),
            json!({"tool_name": "Edit", "tool_use_id": format!("toolu_edit_{}_{rel}", who.agent),
                   "tool_input": {"file_path": abs.display().to_string(), "old_string": "a", "new_string": "b"},
                   "tool_response": {"filePath": abs.display().to_string(), "success": true}}),
        );
    }

    fn bash_pre(&self, who: Who, cwd: &Path, id: &str, command: &str) {
        self.fire(
            who,
            cwd,
            "PreToolUse",
            Some("Bash"),
            json!({"tool_name": "Bash", "tool_use_id": id, "tool_input": {"command": command}}),
        );
    }

    fn bash_post(&self, who: Who, cwd: &Path, id: &str, command: &str) {
        self.fire(
            who,
            cwd,
            "PostToolUse",
            Some("Bash"),
            json!({"tool_name": "Bash", "tool_use_id": id, "tool_input": {"command": command},
                   "tool_response": {"stdout": "", "stderr": "", "interrupted": false}}),
        );
    }

    /// The PostToolUse Claude Code sends when it moves a Bash call to the
    /// background: at launch, with `backgroundTaskId` (I1, finding 279).
    fn bash_post_backgrounded(
        &self,
        who: Who,
        cwd: &Path,
        id: &str,
        command: &str,
        run_in_background: bool,
    ) {
        let mut input = json!({"command": command});
        if run_in_background {
            input["run_in_background"] = json!(true);
        }
        self.fire(
            who,
            cwd,
            "PostToolUse",
            Some("Bash"),
            json!({"tool_name": "Bash", "tool_use_id": id, "tool_input": input,
                   "tool_response": {"stdout": "", "stderr": "", "interrupted": false,
                                     "isImage": false, "noOutputExpected": false,
                                     "backgroundTaskId": format!("b{id}"),
                                     "backgroundCwdHint": "Session cwd remains the same"}}),
        );
    }

    fn stop(&self, who: Who, cwd: &Path) {
        let event = if who.agent_id.is_some() {
            "SubagentStop"
        } else {
            "Stop"
        };
        self.fire(who, cwd, event, None, json!({"stop_hook_active": false}));
    }

    fn hooks_log(&self) -> Vec<Value> {
        fs::read_to_string(self.main.join(".writ/hooks.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    fn seals(&self) -> Vec<Value> {
        let out = self.writ(
            &self.main,
            None,
            &["log", "--all", "--format", "json", "--limit", "500"],
        );
        let mut v: Vec<Value> = serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        v.sort_by(|a, b| b["timestamp"].as_str().cmp(&a["timestamp"].as_str()));
        v.retain(|s| s["agent"]["id"] != "writ-bridge");
        v
    }

    /// Seals recording `rel`, newest first: (agent, spec).
    fn sealers(&self, rel: &str) -> Vec<(String, String)> {
        self.seals()
            .iter()
            .filter(|s| {
                s["changes"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|x| x["path"] == rel))
            })
            .map(|s| {
                (
                    s["agent"]["id"].as_str().unwrap_or_default().to_string(),
                    s["spec_id"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    /// The identity the hook gives a subagent of `parent` with `agent_id`.
    fn sub_identity(parent: &str, agent_id: &str) -> String {
        format!("{parent}-{}", &agent_id[..8])
    }
}

fn write(p: &Path, s: &str) {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(p, s).unwrap();
}

/// Set `p`'s mtime to `at` (nanosecond precise).
fn set_mtime(p: &Path, at: SystemTime) {
    fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Records naming `rel` (path or paths).
fn records_for<'a>(log: &'a [Value], rel: &str) -> Vec<&'a Value> {
    log.iter()
        .filter(|r| {
            r["path"] == rel
                || r["paths"]
                    .as_array()
                    .is_some_and(|ps| ps.iter().any(|x| x == rel))
        })
        .collect()
}

fn sealed_record<'a>(log: &'a [Value], rel: &str) -> Option<&'a Value> {
    records_for(log, rel)
        .into_iter()
        .rev()
        .find(|r| r["outcome"] == "sealed")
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

// ── Rule 1: the spec a worktree seal goes to ───────────────────────────

/// 1a: alpha claimed `sa-wt` inside the worktree and, later, `sa-main` in
/// main. Its Edit in the worktree is sealed under the worktree's claim; its
/// Edit in main under main's.
#[test]
#[ignore = "item 3 rule 1: a worktree seal does not go to the firer's claim in that worktree (sprint 12 item 3, Amis)"]
fn a_worktree_seal_goes_to_the_firers_claim_in_that_worktree_not_its_newest() {
    let p = Project::new("own-claim");
    let wt = p.sibling("wt-own");
    p.claim(&wt, ALPHA.agent, "sa-wt");
    std::thread::sleep(Duration::from_millis(1100));
    p.claim(&p.main, ALPHA.agent, "sa-main");
    p.edit(
        ALPHA,
        &wt,
        "a.txt",
        &numbered(20, &[(3, "alpha in wt-own")]),
    );
    p.edit(
        ALPHA,
        &p.main,
        "b.txt",
        &numbered(20, &[(3, "alpha in main")]),
    );
    let mut f = Failures::default();
    f.check(
        p.sealers("a.txt") == [("alpha".to_string(), "sa-wt".to_string())],
        || {
            format!(
                "the worktree edit goes to sa-wt: {:?}\n{:#?}",
                p.sealers("a.txt"),
                records_for(&p.hooks_log(), "a.txt")
            )
        },
    );
    f.check(
        p.sealers("b.txt") == [("alpha".to_string(), "sa-main".to_string())],
        || format!("the main edit goes to sa-main: {:?}", p.sealers("b.txt")),
    );
    f.assert_none();
}

/// Guard (holds on c3d1f09): with one claim, made in the worktree, the
/// firer's worktree edit is sealed under it.
#[test]
fn guard_a_worktree_seal_goes_to_the_firers_only_claim() {
    let p = Project::new("only-claim");
    let wt = p.sibling("wt-only");
    p.claim(&wt, ALPHA.agent, "sa");
    p.edit(
        ALPHA,
        &wt,
        "a.txt",
        &numbered(20, &[(3, "alpha in wt-only")]),
    );
    assert_eq!(
        p.sealers("a.txt"),
        [("alpha".to_string(), "sa".to_string())]
    );
}

/// 1b: bravo claimed `sb` inside the worktree; a subagent of alpha edits
/// there with no claim of its own. The seal goes to `sb`, its agent is the
/// subagent, and hooks.log says `by: spec_workspace` naming bravo.
#[test]
#[ignore = "item 3 rule 1: a worktree seal does not go to the one spec claimed there (sprint 12 item 3, Amis)"]
fn a_worktree_seal_goes_to_the_one_spec_another_identity_claimed_there() {
    let p = Project::new("foreign-claim");
    let wt = p.sibling("wt-foreign");
    p.claim(&wt, BRAVO.agent, "sb");
    let sub = Who {
        agent: "alpha",
        session: "sess-alpha",
        agent_id: Some("a1111111122222222"),
    };
    p.edit(
        sub,
        &wt,
        "a.txt",
        &numbered(20, &[(4, "subagent in wt-foreign")]),
    );
    let me = Project::sub_identity("alpha", "a1111111122222222");
    let log = p.hooks_log();
    let mut f = Failures::default();
    f.check(
        p.sealers("a.txt") == [(me.clone(), "sb".to_string())],
        || {
            format!(
                "sealed by {me} under sb: {:?}\n{:#?}",
                p.sealers("a.txt"),
                records_for(&log, "a.txt")
            )
        },
    );
    let rec = sealed_record(&log, "a.txt");
    f.check(
        rec.is_some_and(|r| r["by"] == "spec_workspace" && r.to_string().contains("bravo")),
        || format!("the sealed record says by: spec_workspace and names bravo: {rec:#?}"),
    );
    f.assert_none();
}

/// 1c: two foreign open specs in the worktree: no guess, an auto spec.
#[test]
#[ignore = "item 3 rule 1: no auto spec line for two foreign claims (sprint 12 item 3, Amis)"]
fn two_foreign_open_specs_in_a_worktree_mean_an_auto_spec() {
    let p = Project::new("two-foreign");
    let wt = p.sibling("wt-two");
    p.claim(&wt, BRAVO.agent, "sb");
    p.claim(&wt, CHARLIE.agent, "sc");
    p.edit(
        ALPHA,
        &wt,
        "a.txt",
        &numbered(20, &[(5, "alpha in wt-two")]),
    );
    let s = p.sealers("a.txt");
    let log = p.hooks_log();
    let mut f = Failures::default();
    f.check(
        s.len() == 1 && s[0].0 == "alpha" && s[0].1.starts_with("auto-"),
        || format!("sealed by alpha under an auto spec, not sb or sc: {s:?}"),
    );
    f.check(
        records_for(&log, "a.txt").iter().any(|r| {
            let t = r.to_string();
            t.contains("sb") && t.contains("sc")
        }),
        || {
            format!(
                "a hooks.log line names both claims it did not guess between: {:#?}",
                records_for(&log, "a.txt")
            )
        },
    );
    f.assert_none();
}

/// Rule 1 never applies in main: bravo's open claim in the main checkout
/// does not receive alpha's edit there (guard, holds today).
#[test]
fn guard_spec_workspace_routing_never_applies_in_main() {
    let p = Project::new("main-routing");
    p.claim(&p.main, BRAVO.agent, "sb");
    p.edit(
        ALPHA,
        &p.main,
        "a.txt",
        &numbered(20, &[(6, "alpha in main")]),
    );
    let s = p.sealers("a.txt");
    assert!(
        s.len() == 1 && s[0].0 == "alpha" && s[0].1 != "sb",
        "alpha's edit in main never goes to bravo's spec: {s:?}"
    );
}

// ── Rule 2: by cwd inside a worktree ───────────────────────────────────

/// alpha's long Bash window is open in main while bravo's Bash in its
/// worktree writes a.txt there; the write is bravo's by cwd, and alpha's
/// window from the other checkout never competes.
#[test]
#[ignore = "item 3 rule 2: a worktree write is not attributed by cwd (sprint 12 item 3, Amis)"]
fn a_worktree_write_is_attributed_by_cwd_and_main_windows_never_compete() {
    let p = Project::new("cwd");
    let wt = p.sibling("wt-cwd");
    p.claim(&wt, BRAVO.agent, "sb");
    p.claim(&p.main, ALPHA.agent, "sa");
    p.bash_pre(ALPHA, &p.main, "toolu_a_long", "cargo build --release");
    std::thread::sleep(Duration::from_millis(30));
    p.bash_pre(BRAVO, &wt, "toolu_b_1", "make docs");
    std::thread::sleep(Duration::from_millis(20));
    write(&wt.join("a.txt"), &numbered(20, &[(7, "bravo in wt-cwd")]));
    std::thread::sleep(Duration::from_millis(20));
    p.bash_post(BRAVO, &wt, "toolu_b_1", "make docs");
    p.bash_post(ALPHA, &p.main, "toolu_a_long", "cargo build --release");
    let log = p.hooks_log();
    let mut f = Failures::default();
    f.check(
        p.sealers("a.txt") == [("bravo".to_string(), "sb".to_string())],
        || {
            format!(
                "sealed by bravo under sb: {:?}\n{:#?}",
                p.sealers("a.txt"),
                records_for(&log, "a.txt")
            )
        },
    );
    f.check(
        sealed_record(&log, "a.txt").is_some_and(|r| r["by"] == "cwd"),
        || format!("by: cwd: {:#?}", sealed_record(&log, "a.txt")),
    );
    f.check(
        !records_for(&log, "a.txt")
            .iter()
            .any(|r| r["outcome"] == "ambiguous"),
        || "alpha's window in main never makes it ambiguous".to_string(),
    );
    f.assert_none();
}

/// Amis's point 6 case: two background subagents in their own Claude Code
/// worktrees write at the same instant (the 254 shape moved into
/// worktrees: identical mtimes, overlapping windows). Each write is sealed
/// to the subagent whose worktree holds it, by cwd.
#[test]
#[ignore = "item 3 rule 2: same-instant writes in two worktrees are not each attributed by cwd (sprint 12 item 3, Amis)"]
fn two_background_subagents_in_separate_worktrees_writing_at_once_each_get_their_own() {
    let p = Project::new("two-subagents");
    let (ida, idb) = ("aaaa111122223333a", "bbbb444455556666b");
    let (wa, wb) = (p.agent_worktree(ida), p.agent_worktree(idb));
    let sa = Who {
        agent: "alpha",
        session: "sess-alpha",
        agent_id: Some(ida),
    };
    let sb = Who {
        agent: "alpha",
        session: "sess-alpha",
        agent_id: Some(idb),
    };
    p.bash_pre(sa, &wa, "toolu_sa", "python3 gen.py");
    p.bash_pre(sb, &wb, "toolu_sb", "python3 gen.py");
    std::thread::sleep(Duration::from_millis(30));
    write(&wa.join("a.txt"), &numbered(20, &[(8, "from subagent a")]));
    write(&wb.join("a.txt"), &numbered(20, &[(8, "from subagent b")]));
    let at = SystemTime::now();
    set_mtime(&wa.join("a.txt"), at);
    set_mtime(&wb.join("a.txt"), at);
    std::thread::sleep(Duration::from_millis(30));
    p.bash_post(sa, &wa, "toolu_sa", "python3 gen.py");
    p.bash_post(sb, &wb, "toolu_sb", "python3 gen.py");
    let (ma, mb) = (
        Project::sub_identity("alpha", ida),
        Project::sub_identity("alpha", idb),
    );
    let seals = p.seals();
    let mut f = Failures::default();
    for (me, wt) in [(&ma, &wa), (&mb, &wb)] {
        let wsname = wt.file_name().unwrap().to_string_lossy().to_string();
        let mine: Vec<&Value> = seals
            .iter()
            .filter(|s| s["agent"]["id"] == me.as_str())
            .filter(|s| {
                s["changes"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|x| x["path"] == "a.txt"))
            })
            .collect();
        f.check(
            mine.len() == 1 && mine[0].to_string().contains(&wsname),
            || format!("{me}: exactly one seal of a.txt, from {wsname}: {mine:#?}"),
        );
    }
    let log = p.hooks_log();
    let sealed: Vec<&Value> = records_for(&log, "a.txt")
        .into_iter()
        .filter(|r| r["outcome"] == "sealed")
        .collect();
    f.check(
        sealed.len() == 2 && sealed.iter().all(|r| r["by"] == "cwd"),
        || format!("two sealed records, both by: cwd: {sealed:#?}"),
    );
    f.check(
        !records_for(&log, "a.txt")
            .iter()
            .any(|r| r["outcome"] == "ambiguous"),
        || "no ambiguity between the two worktrees".to_string(),
    );
    f.assert_none();
}

// ── Rule 3: the exact window in a shared tree ──────────────────────────

/// Two identities had windows; only alpha's covers the write (bravo's
/// closed more than 5 s before it, outside 254's span). Sealed to alpha,
/// `by: exact_window`.
#[test]
#[ignore = "item 3 rule 3: the shared tree seal does not say by: exact_window (sprint 12 item 3, Amis)"]
fn in_a_shared_tree_the_one_covering_window_seals_by_exact_window() {
    let p = Project::new("exact");
    p.claim(&p.main, ALPHA.agent, "sa");
    p.claim(&p.main, BRAVO.agent, "sb");
    p.bash_pre(BRAVO, &p.main, "toolu_b_early", "ls");
    p.bash_post(BRAVO, &p.main, "toolu_b_early", "ls");
    std::thread::sleep(Duration::from_millis(5200));
    p.bash_pre(ALPHA, &p.main, "toolu_a_1", "python3 tools/fmt.py");
    std::thread::sleep(Duration::from_millis(30));
    write(
        &p.main.join("b.txt"),
        &numbered(20, &[(9, "alpha by window")]),
    );
    std::thread::sleep(Duration::from_millis(30));
    p.bash_post(ALPHA, &p.main, "toolu_a_1", "python3 tools/fmt.py");
    let log = p.hooks_log();
    let mut f = Failures::default();
    f.check(
        p.sealers("b.txt") == [("alpha".to_string(), "sa".to_string())],
        || format!("sealed by alpha: {:?}", p.sealers("b.txt")),
    );
    f.check(
        sealed_record(&log, "b.txt").is_some_and(|r| r["by"] == "exact_window"),
        || format!("by: exact_window: {:#?}", records_for(&log, "b.txt")),
    );
    f.assert_none();
}

/// Guard: 254's ask and `window_only` stay. With no other identity's window
/// anywhere, a lone window still seals and says `by: window_only` (holds
/// today, window_254.rs).
#[test]
fn guard_a_lone_window_still_seals_by_window_only() {
    let p = Project::new("lone");
    p.claim(&p.main, ALPHA.agent, "sa");
    p.bash_pre(ALPHA, &p.main, "toolu_a_lone", "cargo build --release");
    std::thread::sleep(Duration::from_millis(30));
    write(&p.main.join("b.txt"), &numbered(20, &[(10, "alpha alone")]));
    std::thread::sleep(Duration::from_millis(30));
    p.bash_post(ALPHA, &p.main, "toolu_a_lone", "cargo build --release");
    let log = p.hooks_log();
    assert_eq!(
        p.sealers("b.txt"),
        [("alpha".to_string(), "sa".to_string())]
    );
    assert!(
        records_for(&log, "b.txt")
            .iter()
            .any(|r| r["by"] == "window_only"),
        "{:#?}",
        records_for(&log, "b.txt")
    );
}

// ── Rule 4: a backgrounded Bash call (279) ─────────────────────────────

/// The 279 repro: djo once sealed CHANGELOG.md. amis's Bash call is moved
/// to the background (PostToolUse at launch with backgroundTaskId); its
/// process writes CHANGELOG.md after that PostToolUse. djo's SubagentStop
/// drain then must not seal it (amis's window is still open); amis's own
/// Stop seals it to amis. Run for both shapes: `backgroundTaskId` alone, and
/// `run_in_background: true` in the input.
#[test]
#[ignore = "item 3 rule 4 (279): a backgrounded Bash window closes at launch and another identity's drain claims its write (sprint 12 item 3, Amis)"]
fn a_backgrounded_bash_window_stays_open_and_its_late_write_is_its_own() {
    let mut f = Failures::default();
    for (tag, rib) in [("bg-id", false), ("bg-input", true)] {
        let p = Project::new(tag);
        let djo = Who {
            agent: "cc",
            session: "sess-cc",
            agent_id: Some("a8e0f33329b2e9129"),
        };
        let amis = Who {
            agent: "cc",
            session: "sess-cc",
            agent_id: Some("a7921df866bf34be0"),
        };
        let (djo_id, amis_id) = (
            Project::sub_identity("cc", "a8e0f33329b2e9129"),
            Project::sub_identity("cc", "a7921df866bf34be0"),
        );
        p.edit(
            djo,
            &p.main,
            "CHANGELOG.md",
            &numbered(20, &[(1, "djo's release line")]),
        );
        let cmd = "python3 - <<'EOF'\np='CHANGELOG.md'\nopen(p,'a').write('x')\nEOF\ncargo test -p writ-cli";
        p.bash_pre(amis, &p.main, "toolu_bg", cmd);
        p.bash_post_backgrounded(amis, &p.main, "toolu_bg", cmd, rib);
        std::thread::sleep(Duration::from_millis(40));
        write(
            &p.main.join("CHANGELOG.md"),
            &numbered(20, &[(1, "djo's release line"), (2, "amis's late line")]),
        );
        std::thread::sleep(Duration::from_millis(40));
        p.stop(djo, &p.main);
        let after_djo = p.sealers("CHANGELOG.md");
        f.check(
            after_djo.iter().filter(|(a, _)| *a == djo_id).count() == 1,
            || {
                format!(
                    "{tag}: djo's Stop does not seal amis's late write: {after_djo:?}\n{:#?}",
                    records_for(&p.hooks_log(), "CHANGELOG.md")
                )
            },
        );
        p.stop(amis, &p.main);
        let after_amis = p.sealers("CHANGELOG.md");
        f.check(
            after_amis.first().is_some_and(|(a, _)| *a == amis_id),
            || {
                format!(
                    "{tag}: amis's Stop seals its own late write: {after_amis:?}\n{:#?}",
                    records_for(&p.hooks_log(), "CHANGELOG.md")
                )
            },
        );
    }
    f.assert_none();
}

/// The stale limit: a backgrounded window older than the named 30 minute
/// constant is closed by the next firing, and hooks.log says so.
#[test]
#[ignore = "item 3 rule 4: an open background window past the stale limit is closed silently or not at all (sprint 12 item 3, Amis)"]
fn a_background_window_past_the_stale_limit_closes_with_a_hooks_log_line() {
    let p = Project::new("stale");
    let amis = Who {
        agent: "cc",
        session: "sess-cc",
        agent_id: Some("a7921df866bf34be0"),
    };
    p.bash_pre(amis, &p.main, "toolu_stale", "cargo test");
    p.bash_post_backgrounded(amis, &p.main, "toolu_stale", "cargo test", false);
    // Age the window record: started (and launched) 31 minutes ago.
    let dir = p.main.join(".writ/agents/claudecode/bash");
    let old = (chrono::Utc::now() - chrono::Duration::minutes(31)).to_rfc3339();
    let mut aged = 0;
    for e in fs::read_dir(&dir).unwrap().flatten() {
        let mut v: Value = serde_json::from_str(&fs::read_to_string(e.path()).unwrap()).unwrap();
        if v["tool_use_id"] == "toolu_stale" {
            v["at"] = json!(old);
            if !v["end"].is_null() {
                v["end"] = json!(old);
            }
            fs::write(e.path(), v.to_string()).unwrap();
            aged += 1;
        }
    }
    assert_eq!(
        aged,
        1,
        "fixture: the backgrounded window record exists in {}",
        dir.display()
    );
    p.edit(
        ALPHA,
        &p.main,
        "a.txt",
        &numbered(20, &[(11, "alpha later")]),
    );
    let log = p.hooks_log();
    let closes: Vec<&Value> = log
        .iter()
        .filter(|r| r.to_string().contains("toolu_stale"))
        .filter(|r| {
            let words = format!(
                "{} {}",
                r["outcome"].as_str().unwrap_or(""),
                r["detail"].as_str().unwrap_or("")
            );
            words.contains("stale")
        })
        .collect();
    assert!(
        !closes.is_empty(),
        "a hooks.log record closes toolu_stale and says stale in its outcome or detail: {log:#?}"
    );
}

/// The CHANGELOG.md guard: djo sealed CHANGELOG.md; amis then edits it with
/// the Edit tool (sealed to amis at once). djo's Stop sees its sealed mark
/// changed, but no window of djo's covers the change: djo does not drain it.
/// Guard (holds on c3d1f09): the Edit tool shape; rule 4's failing shape is
/// the backgrounded Bash write above.
#[test]
fn an_identity_never_drains_a_path_another_sealed_when_no_own_window_covers_the_change() {
    let p = Project::new("no-drain");
    let djo = Who {
        agent: "cc",
        session: "sess-cc",
        agent_id: Some("a8e0f33329b2e9129"),
    };
    let amis = Who {
        agent: "cc",
        session: "sess-cc",
        agent_id: Some("a7921df866bf34be0"),
    };
    let djo_id = Project::sub_identity("cc", "a8e0f33329b2e9129");
    p.edit(
        djo,
        &p.main,
        "CHANGELOG.md",
        &numbered(20, &[(1, "djo's line")]),
    );
    std::thread::sleep(Duration::from_millis(30));
    p.edit(
        amis,
        &p.main,
        "CHANGELOG.md",
        &numbered(20, &[(1, "djo's line"), (3, "amis's line")]),
    );
    std::thread::sleep(Duration::from_millis(30));
    p.stop(djo, &p.main);
    let s = p.sealers("CHANGELOG.md");
    assert_eq!(
        s.iter().filter(|(a, _)| *a == djo_id).count(),
        1,
        "djo sealed CHANGELOG.md once (its own edit), never amis's change: {s:?}\n{:#?}",
        records_for(&p.hooks_log(), "CHANGELOG.md")
    );
}

// ── Rule 5: every sealed or asked record names its by ──────────────────

/// A mix of shapes: an Edit (edit_tool), a Bash whose command names the file
/// (command_text), a lone window (window_only), an ambiguous ask. Every
/// record whose outcome is sealed or ambiguous carries `by` from the seven.
#[test]
#[ignore = "item 3 rule 5: sealed and asked records do not all name their by (sprint 12 item 3, Amis)"]
fn every_sealed_or_asked_record_names_its_by() {
    let p = Project::new("by");
    p.claim(&p.main, ALPHA.agent, "sa");
    p.claim(&p.main, BRAVO.agent, "sb");
    p.edit(ALPHA, &p.main, "a.txt", &numbered(20, &[(12, "edit tool")]));
    p.bash_pre(ALPHA, &p.main, "toolu_text", "sed -i '' 's/x/y/' b.txt");
    write(
        &p.main.join("b.txt"),
        &numbered(20, &[(13, "named by the command")]),
    );
    p.bash_post(ALPHA, &p.main, "toolu_text", "sed -i '' 's/x/y/' b.txt");
    // Two overlapping windows, neither names the file: the ask.
    p.bash_pre(ALPHA, &p.main, "toolu_amb_a", "make");
    p.bash_pre(BRAVO, &p.main, "toolu_amb_b", "make");
    std::thread::sleep(Duration::from_millis(30));
    write(
        &p.main.join("CHANGELOG.md"),
        &numbered(20, &[(14, "nobody can tell")]),
    );
    std::thread::sleep(Duration::from_millis(30));
    p.bash_post(ALPHA, &p.main, "toolu_amb_a", "make");
    p.bash_post(BRAVO, &p.main, "toolu_amb_b", "make");
    let log = p.hooks_log();
    let decided: Vec<&Value> = log
        .iter()
        .filter(|r| r["outcome"] == "sealed" || r["outcome"] == "ambiguous")
        .collect();
    assert!(
        decided.len() >= 3,
        "fixture: sealed and asked records exist: {log:#?}"
    );
    let missing: Vec<&&Value> = decided
        .iter()
        .filter(|r| !r["by"].as_str().is_some_and(|b| BY.contains(&b)))
        .collect();
    assert!(
        missing.is_empty(),
        "every sealed or asked record names its by, one of {BY:?}: {missing:#?}"
    );
    let want = [("a.txt", "edit_tool"), ("b.txt", "command_text")];
    for (path, by) in want {
        assert!(
            sealed_record(&log, path).is_some_and(|r| r["by"] == by),
            "{path}: by {by}: {:#?}",
            records_for(&log, path)
        );
    }
}
