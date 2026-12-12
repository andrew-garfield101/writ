//! Finding 254 (0.4.7 plan item 16): a seal is a claim of authorship, so
//! the hook does not seal a path to an agent on the evidence that only its
//! Bash window was open when the path changed. Assertions written before
//! the code (retro rule 1); failing tests are `#[ignore]`d with 254.
//!
//! The live shape (2026-12-12 21:24:52 to 21:27:12 UTC, hooks.log): bri's
//! long Bash window (cargo build in a scratch copy, 140 s) was open when
//! CHANGELOG.md changed; amis's short window had closed about 0 to 160 ms
//! before the file's mtime and attributed nothing; bri's command never
//! named the file; the hook sealed CHANGELOG.md to bri as the only
//! candidate (`agents` absent, `by_text` empty).
//!
//! Ruling (CC): when the only evidence for a path is one open window (no
//! command text match, path not in that agent's spec scope or earlier
//! seals), the hook leaves it unsealed and asks with the one line, as when
//! it cannot tell; when another agent's window closed within a short span
//! before the write, the record names that agent as the likelier writer;
//! any attribution made without text or scope evidence says so on the
//! record (`by: window_only`).
//!
//! The windows are built the way Claude Code builds them: each test fires
//! the PreToolUse and PostToolUse hook commands `writ init -y` registers,
//! with `sh -c` and the documented stdin. The write's mtime is set to the
//! nanosecond (A's recorded window end plus 3 ms), so the shape does not
//! depend on this machine's clocks.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

const ALPHA: &str = "alpha"; // A: the short window that closes just before the write
const BRAVO: &str = "bravo"; // B: the long window open over the write
const PATH: &str = "CHANGES.md";

struct Project {
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

impl Project {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("writ-w254-{tag}-{}-{nanos}", std::process::id()));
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
        p.write(PATH, &numbered(40, &[]));
        p.git_ok(&["add", "-A"]);
        p.git_ok(&["commit", "-q", "-m", "init"]);
        p.ok(Who::Agent("human"), &["init", "-y"]);
        p.git_ok(&["add", "-A"]);
        p.git_ok(&["commit", "-q", "--no-verify", "-m", "writ init"]);
        p
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn write(&self, rel: &str, content: &str) {
        fs::write(self.path(rel), content).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path(rel)).unwrap_or_default()
    }

    fn cmd(&self, program: &str, who: Who) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.root)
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
        if let Who::Agent(a) = who {
            c.env("WRIT_AGENT_ID", a);
        }
        c
    }

    fn writ(&self, who: Who, args: &[&str]) -> Output {
        self.cmd(self.bin.join("writ").to_str().unwrap(), who)
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, who: Who, args: &[&str]) -> Output {
        let out = self.writ(who, args);
        assert!(
            out.status.success(),
            "writ {args:?} as {who:?} failed ({:?}):\n{}",
            out.status.code(),
            text(&out)
        );
        out
    }

    fn git_ok(&self, args: &[&str]) -> String {
        let out = self
            .cmd("git", Who::Agent("human"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The writ hook commands registered on `event` (for a tool event:
    /// whose matcher covers `tool`).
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

    /// Fire every writ hook on `event` as `agent`, with the documented
    /// stdin plus `extra`. Returns what the hooks handed back to the agent.
    fn fire(
        &self,
        agent: &str,
        session: &str,
        event: &str,
        tool: Option<&str>,
        extra: Value,
    ) -> Vec<String> {
        let mut stdin = json!({
            "session_id": session,
            "transcript_path": format!("/tmp/claude-fixture/{session}.jsonl"),
            "cwd": self.root.display().to_string(),
            "permission_mode": "default",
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
                .cmd("sh", Who::Agent(agent))
                .env("CLAUDE_PROJECT_DIR", &self.root)
                .env("CLAUDE_CODE_SESSION_ID", session)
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
                let v: Value = serde_json::from_str(&s).unwrap_or_else(|e| panic!("{e}: {s}"));
                if let Some(ctx) = v["hookSpecificOutput"]["additionalContext"].as_str() {
                    told.push(ctx.to_string());
                }
            }
        }
        told
    }

    /// A Bash call's PreToolUse.
    fn bash_pre(&self, agent: &str, session: &str, id: &str, command: &str) {
        self.fire(
            agent,
            session,
            "PreToolUse",
            Some("Bash"),
            json!({"tool_name": "Bash", "tool_use_id": id, "tool_input": {"command": command}}),
        );
    }

    /// The same call's PostToolUse; what the hook told the agent.
    fn bash_post(&self, agent: &str, session: &str, id: &str, command: &str) -> Vec<String> {
        self.fire(
            agent,
            session,
            "PostToolUse",
            Some("Bash"),
            json!({"tool_name": "Bash", "tool_use_id": id, "tool_input": {"command": command},
                   "tool_response": {"stdout": "", "stderr": "", "interrupted": false}}),
        )
    }

    /// An Edit tool call on `rel` (sealed by the hook at once).
    fn edit(&self, agent: &str, session: &str, rel: &str) -> Vec<String> {
        let abs = self.path(rel).display().to_string();
        self.fire(
            agent,
            session,
            "PostToolUse",
            Some("Edit"),
            json!({"tool_name": "Edit", "tool_use_id": format!("toolu_e_{agent}"),
                   "tool_input": {"file_path": abs, "old_string": "a", "new_string": "b"},
                   "tool_response": {"filePath": abs, "success": true}}),
        )
    }

    fn hooks_log(&self) -> Vec<Value> {
        self.read(".writ/hooks.log")
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect()
    }

    /// When `agent`'s Bash window `id` closed, from its window record.
    fn window_end(&self, agent: &str) -> chrono::DateTime<chrono::Utc> {
        let dir = self.path(".writ/agents/claudecode/bash");
        for e in fs::read_dir(&dir).unwrap().flatten() {
            let v: Value = serde_json::from_str(&fs::read_to_string(e.path()).unwrap()).unwrap();
            if v["agent"] == agent {
                if let Some(end) = v["end"].as_str() {
                    return chrono::DateTime::parse_from_rfc3339(end).unwrap().into();
                }
            }
        }
        panic!("fixture: no closed window for {agent} in {}", dir.display());
    }

    /// Write `rel` and set its mtime to `at` (nanosecond precise).
    fn write_at(&self, rel: &str, content: &str, at: chrono::DateTime<chrono::Utc>) {
        self.write(rel, content);
        let t = std::time::UNIX_EPOCH
            + std::time::Duration::from_nanos(at.timestamp_nanos_opt().unwrap() as u64);
        fs::File::options()
            .write(true)
            .open(self.path(rel))
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    /// Agents whose seals record `rel` (newest first).
    fn sealers_of(&self, rel: &str) -> Vec<String> {
        self.seals()
            .iter()
            .filter(|s| {
                s["changes"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|x| x["path"] == rel))
            })
            .filter_map(|s| s["agent"]["id"].as_str().map(str::to_string))
            // The baseline import records every tracked file; not an agent.
            .filter(|a| a != "writ-bridge")
            .collect()
    }

    fn seals(&self) -> Vec<Value> {
        let out = self.writ(
            Who::Agent("human"),
            &["log", "--all", "--format", "json", "--limit", "500"],
        );
        serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(self.root.parent().unwrap());
        }
    }
}

/// Who runs a command: an identity by WRIT_AGENT_ID, or a person at a
/// shell (no agent variable and no Claude Code variable, as the walker).
#[derive(Debug, Clone, Copy)]
enum Who<'a> {
    Agent(&'a str),
    Person,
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

fn numbered(n: usize, edits: &[(usize, &str)]) -> String {
    (0..n)
        .map(|i| match edits.iter().find(|(k, _)| *k == i) {
            Some((_, s)) => format!("line {i} {s}\n"),
            None => format!("line {i}\n"),
        })
        .collect()
}

/// The two window shape. B's Bash call opens; A's short call opens and
/// closes; PATH is written 3 ms after A's recorded close, while B's window
/// is still open; B's call closes. B's command is `b_command`.
fn two_windows(tag: &str, b_command: &str) -> (Project, Vec<String>) {
    let p = Project::new(tag);
    p.bash_pre(BRAVO, "sess-b", "toolu_b_1", b_command);
    std::thread::sleep(Duration::from_millis(30));
    p.bash_pre(ALPHA, "sess-a", "toolu_a_1", "make docs");
    std::thread::sleep(Duration::from_millis(30));
    p.bash_post(ALPHA, "sess-a", "toolu_a_1", "make docs");
    std::thread::sleep(Duration::from_millis(20));
    let a_end = p.window_end(ALPHA);
    let at = a_end + chrono::Duration::milliseconds(3);
    assert!(
        at < chrono::Utc::now(),
        "fixture: the write is after A's close"
    );
    p.write_at(PATH, &numbered(40, &[(3, "changed")]), at);
    std::thread::sleep(Duration::from_millis(30));
    let told = p.bash_post(BRAVO, "sess-b", "toolu_b_1", b_command);
    (p, told)
}

fn records_for<'a>(log: &'a [Value], agent: &str) -> Vec<&'a Value> {
    log.iter()
        .filter(|r| r["agent"] == agent)
        .filter(|r| {
            r["path"] == PATH
                || r["paths"]
                    .as_array()
                    .is_some_and(|ps| ps.iter().any(|x| x == PATH))
        })
        .collect()
}

/// True when a field other than `agent` names `who`.
fn names_other(r: &Value, who: &str) -> bool {
    r.as_object().is_some_and(|m| {
        m.iter()
            .filter(|(k, _)| k.as_str() != "agent")
            .any(|(_, v)| match v {
                Value::String(s) => s == who,
                Value::Array(a) => a.iter().any(|x| x == who),
                _ => false,
            })
    })
}

#[test]
#[ignore = "finding 254: the hook seals a path to the only open window with no other evidence (0.4.7 item 16, Amis)"]
fn f254_sole_open_window_without_text_or_scope_does_not_seal_and_names_the_likelier_writer() {
    let (p, told) = two_windows("two", "cargo build --release");
    let log = p.hooks_log();
    let mine = records_for(&log, BRAVO);
    assert!(
        p.sealers_of(PATH).is_empty(),
        "254: {PATH} is not sealed on B's window alone; sealed by {:?}; B's records: {mine:#?}",
        p.sealers_of(PATH)
    );
    assert!(
        !mine.iter().any(|r| r["outcome"] == "sealed"
            || (r["outcome"] == "attributed"
                && r["paths"]
                    .as_array()
                    .is_some_and(|ps| ps.iter().any(|x| x == PATH)))),
        "254: B's PostToolUse attributes nothing for {PATH}: {mine:#?}"
    );
    let line = told.join("\n");
    assert!(
        line.contains(PATH) && line.contains(&format!("writ seal --paths {PATH}")),
        "254: B is asked with the one line: {told:?}"
    );
    assert!(
        mine.iter().any(|r| names_other(r, ALPHA)),
        "254: a record for {PATH} names {ALPHA} (its window closed just before the write) as the likelier writer: {mine:#?}"
    );
}

/// Guard (passes on d44b3ab): with text evidence, B's command names the
/// file, the seal to B still happens.
#[test]
fn g254_text_evidence_still_seals_to_the_window_whose_command_names_the_file() {
    let cmd = format!("python3 tools/gen_changes.py > {PATH}");
    let (p, _) = two_windows("text", &cmd);
    assert_eq!(
        p.sealers_of(PATH),
        [BRAVO],
        "{:#?}",
        records_for(&p.hooks_log(), BRAVO)
    );
}

/// Guard (passes on d44b3ab): the drain shape from 21:20:56. A's Edit is
/// sealed by the hook; the file then changes while B's Bash window is open
/// and A's Stop drains it: skipped, naming B, not sealed to A again.
#[test]
fn g254_drain_skips_a_write_that_falls_in_another_agents_command() {
    let p = Project::new("drain");
    p.write(PATH, &numbered(40, &[(1, "A")]));
    assert!(
        p.edit(ALPHA, "sess-a", PATH).is_empty(),
        "fixture: A's edit seals"
    );
    assert_eq!(p.sealers_of(PATH), [ALPHA], "fixture");
    p.bash_pre(BRAVO, "sess-b", "toolu_b_9", "cargo build --release");
    std::thread::sleep(Duration::from_millis(30));
    p.write(PATH, &numbered(40, &[(1, "A"), (7, "later")]));
    std::thread::sleep(Duration::from_millis(30));
    p.fire(
        ALPHA,
        "sess-a",
        "Stop",
        None,
        json!({"stop_hook_active": false}),
    );
    let log = p.hooks_log();
    assert!(
        log.iter().any(|r| r["event"] == "drain"
            && r["path"] == PATH
            && r["agent"] == ALPHA
            && r["outcome"] == "skipped"
            && names_other(r, BRAVO)),
        "the drain skip record names {BRAVO}: {:#?}",
        records_for(&log, ALPHA)
    );
    assert_eq!(p.sealers_of(PATH), [ALPHA], "not sealed to {ALPHA} again");
}

/// (d) A lone window (ruling refined by CC, 2026-12-12): B is the only
/// agent with a window open or closing anywhere near the write, and its
/// command never names the file. A lone agent keeps sealing (finding 153):
/// the path is sealed to B, and the record says the attribution was by
/// window only (`by: window_only`).
#[test]
#[ignore = "finding 254: a window only attribution is not marked on the record (0.4.7 item 16, Amis)"]
fn f254_a_lone_window_seals_and_marks_the_record_window_only() {
    let p = Project::new("lone");
    p.bash_pre(BRAVO, "sess-b", "toolu_b_2", "cargo build --release");
    std::thread::sleep(Duration::from_millis(30));
    p.write(PATH, &numbered(40, &[(3, "changed")]));
    std::thread::sleep(Duration::from_millis(30));
    let told = p.bash_post(BRAVO, "sess-b", "toolu_b_2", "cargo build --release");
    let log = p.hooks_log();
    let mine = records_for(&log, BRAVO);
    assert_eq!(
        p.sealers_of(PATH),
        [BRAVO],
        "254: a lone agent's window still seals ({PATH}); told {told:?}; records {mine:#?}"
    );
    assert!(
        told.is_empty(),
        "254: a lone window seal asks nothing: {told:?}"
    );
    assert!(
        mine.iter().any(|r| r["by"] == "window_only"),
        "254: the seal on window evidence alone says so (by: window_only): {mine:#?}"
    );
}
