//! Finding 270 (0.4.7 plan item 20): chat text becomes the auto spec title
//! and is committed to git. Assertions written before the code (retro rule
//! 1); failing tests are `#[ignore]`d with 270.
//!
//! Repro (Bri, brew 0.4.6, TEAM_WRIT_DOCS/evidence/0.4.7-usability/
//! f270-auto-spec-title): the prompt "ugh my landlord called again,
//! anyway. Fix the health line please." then an Edit with no claimed spec
//! gives `auto-1a1d64b4  ugh-my-landlord-called-again-anyway`; `spec done`
//! prints it as the summary, and `finish -y` commits
//! `writ: ugh my landlord called again, anyway.` with the same text on the
//! receipt line of the commit body. And `writ spec add --id X -s "..."`
//! exits 2 (`unexpected argument '-s'`), which is how CC's edit landed on
//! an auto spec in the first place.
//!
//! Ruling (CC, option a): an auto spec is titled from the work (tool and
//! paths of its first seal, the form the seal summary already uses:
//! `auto: <tool> <path>`); prompt text never reaches specs, receipts,
//! commit subjects or logs; `spec add -s` is accepted as the summary.
//!
//! The hook is fired the way Claude Code fires it: the commands `writ init
//! -y` registers, `sh -c`, the documented stdin, the main agent (no
//! `agent_id`, identity from `CLAUDE_CODE_SESSION_ID`).

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::{json, Value};

const SESSION: &str = "sess-270";
const APP: &str = "app.txt";
/// A token that exists only in the user's chat line, never in the work.
const CHAT: &str = "Marmalade";
/// The prompt: chatter first, the task second (the 270 shape).
const PROMPT: &str =
    "ugh Marmalade the landlord called again, anyway. Fix the health line please.\nand thanks";

struct Project {
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(self.root.parent().unwrap());
        }
    }
}

impl Project {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("writ-f270-{tag}-{}-{nanos}", std::process::id()));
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
        p.write(APP, "one\n");
        p.git_ok(&["add", "-A"]);
        p.git_ok(&["commit", "-q", "-m", "init"]);
        p.ok(&["init", "-y"]);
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

    /// A process as the main Claude Code agent of SESSION would run it (no
    /// WRIT_AGENT_ID; identity from the session).
    fn cmd(&self, program: &str) -> Command {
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
            .env("CLAUDE_CODE_SESSION_ID", SESSION)
            .env("CLAUDE_PROJECT_DIR", &self.root)
            .stdin(Stdio::null());
        c
    }

    fn writ(&self, args: &[&str]) -> Output {
        self.cmd(self.bin.join("writ").to_str().unwrap())
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.writ(args);
        assert!(
            out.status.success(),
            "writ {args:?} failed ({:?}):\n{}",
            out.status.code(),
            text(&out)
        );
        text(&out)
    }

    fn git_ok(&self, args: &[&str]) -> String {
        let out = self.cmd("git").args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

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

    fn fire(&self, event: &str, tool: Option<&str>, extra: Value) {
        let mut stdin = json!({
            "session_id": SESSION,
            "transcript_path": format!("/tmp/claude-fixture/{SESSION}.jsonl"),
            "cwd": self.root.display().to_string(),
            "permission_mode": "default",
            "hook_event_name": event,
        });
        if let (Some(m), Some(x)) = (stdin.as_object_mut(), extra.as_object()) {
            for (k, v) in x {
                m.insert(k.clone(), v.clone());
            }
        }
        for c in self.hook_commands(event, tool) {
            let mut child = self
                .cmd("sh")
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

    fn prompt(&self, prompt: &str) {
        self.fire("UserPromptSubmit", None, json!({ "prompt": prompt }));
    }

    fn edit(&self, rel: &str, content: &str) {
        self.write(rel, content);
        let abs = self.path(rel).display().to_string();
        self.fire(
            "PostToolUse",
            Some("Edit"),
            json!({"tool_name": "Edit", "tool_use_id": "toolu_270",
                   "tool_input": {"file_path": abs, "old_string": "one", "new_string": "two"},
                   "tool_response": {"filePath": abs, "success": true}}),
        );
    }

    fn stop(&self) {
        self.fire("Stop", None, json!({"stop_hook_active": false}));
    }

    fn specs(&self) -> Vec<Value> {
        let out = self.writ(&["spec", "status", "--format", "json"]);
        serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    /// The one auto spec the hook opened.
    fn auto_spec(&self) -> Value {
        let autos: Vec<Value> = self
            .specs()
            .into_iter()
            .filter(|s| !s["auto"].is_null())
            .collect();
        assert_eq!(autos.len(), 1, "fixture: one auto spec: {autos:#?}");
        autos[0].clone()
    }

    fn seals(&self) -> Vec<Value> {
        let out = self.writ(&["log", "--all", "--format", "json", "--limit", "100"]);
        serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }
}

/// The 270 shape: the chat prompt, then the agent's Edit of APP with no
/// claimed spec, then Stop. Returns the auto spec's id.
fn chat_then_edit(tag: &str) -> (Project, String) {
    let p = Project::new(tag);
    p.prompt(PROMPT);
    p.edit(APP, "one\nhealth\n");
    p.stop();
    let id = p.auto_spec()["id"].as_str().unwrap().to_string();
    (p, id)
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

fn has_chat(s: &str) -> bool {
    s.to_lowercase().contains(&CHAT.to_lowercase())
}

// ── The auto spec title ────────────────────────────────────────────────

#[test]
#[ignore = "finding 270: the auto spec is titled from the user's chat prompt (0.4.7 item 20, Amis)"]
fn f270_auto_spec_title_is_the_work_not_the_prompt() {
    let (p, _) = chat_then_edit("title");
    let spec = p.auto_spec();
    let fields = format!(
        "title {:?} slug {:?} description {:?}",
        spec["title"], spec["slug"], spec["description"]
    );
    assert!(
        !has_chat(&fields),
        "270: no prompt text in the spec record: {fields}"
    );
    let title = spec["title"].as_str().unwrap_or_default();
    assert!(
        title.contains("Edit") && title.contains(APP),
        "270: the title names the tool and path of its first seal: {title:?}"
    );
}

// ── spec done ──────────────────────────────────────────────────────────

#[test]
#[ignore = "finding 270: spec done prints the chat prompt as the spec's summary (0.4.7 item 20, Amis)"]
fn f270_spec_done_summary_carries_no_prompt_text() {
    let (p, id) = chat_then_edit("done");
    let out = p.ok(&["spec", "done", &id]);
    assert!(
        !has_chat(&out),
        "270: spec done prints no prompt text:\n{out}"
    );
    assert!(out.contains(APP), "270: spec done names the work:\n{out}");
}

// ── finish: the receipt and the commit ─────────────────────────────────

#[test]
#[ignore = "finding 270: finish commits the chat prompt as the subject and receipt (0.4.7 item 20, Amis)"]
fn f270_commit_subject_and_receipt_carry_no_prompt_text() {
    let (p, id) = chat_then_edit("finish");
    p.ok(&["spec", "done", &id]);
    let dry = p.ok(&["finish", "--dry-run"]);
    let real = p.ok(&["finish", "-y"]);
    let subject = p.git_ok(&["log", "-1", "--format=%s"]);
    let body = p.git_ok(&["log", "-1", "--format=%b"]);
    let mut bad = vec![];
    for (what, s) in [
        ("finish --dry-run", &dry),
        ("finish -y", &real),
        ("commit subject", &subject),
        ("commit body (receipt)", &body),
    ] {
        if has_chat(s) {
            bad.push(format!("{what}:\n{s}"));
        }
    }
    assert!(
        bad.is_empty(),
        "270: no prompt text in:\n{}",
        bad.join("\n---\n")
    );
    assert!(
        subject.contains(APP),
        "270: the subject names the work: {subject:?}"
    );
    assert!(
        p.git_ok(&["show", "--name-only", "--format=", "HEAD"])
            .lines()
            .any(|l| l == APP),
        "fixture: the commit carries {APP}"
    );
}

// ── logs ───────────────────────────────────────────────────────────────

#[test]
#[ignore = "finding 270: writ log, status and spec status show the chat prompt (0.4.7 item 20, Amis)"]
fn f270_logs_and_status_carry_no_prompt_text() {
    let (p, id) = chat_then_edit("logs");
    let mut bad = vec![];
    for args in [
        &["log", "--all"][..],
        &["log", "--all", "--format", "json"],
        &["spec", "status"],
        &["spec", "show", &id],
        &["status", "--format", "json"],
        &["status", "--format", "human"],
    ] {
        let out = text(&p.writ(args));
        if has_chat(&out) {
            bad.push(format!("writ {}:\n{out}", args.join(" ")));
        }
    }
    let hooks = p.read(".writ/hooks.log");
    if has_chat(&hooks) {
        bad.push(format!(".writ/hooks.log:\n{hooks}"));
    }
    assert!(
        bad.is_empty(),
        "270: no prompt text in:\n{}",
        bad.join("\n---\n")
    );
}

// ── spec add -s ────────────────────────────────────────────────────────

#[test]
#[ignore = "finding 270: spec add rejects -s (0.4.7 item 20, Amis)"]
fn f270_spec_add_accepts_s_as_the_summary() {
    let p = Project::new("add-s");
    p.ok(&["spec", "add", "--id", "x270", "-s", "t"]);
    let s = p
        .specs()
        .into_iter()
        .find(|s| s["id"] == "x270")
        .expect("270: spec x270 exists");
    assert_eq!(s["title"], "t", "270: -s is the summary: {s:#?}");
    p.ok(&["spec", "add", "-s", "health check line"]);
    assert!(
        p.specs().iter().any(|s| s["title"] == "health check line"),
        "270: spec add -s without --id: {:#?}",
        p.specs()
    );
}

// ── Guards ─────────────────────────────────────────────────────────────

/// Guard (passes on HEAD): the hook's seal summary names the tool and path
/// (`auto: Edit app.txt`), the form the auto spec title is to take.
#[test]
fn g270_auto_seal_summary_names_the_tool_and_path() {
    let (p, id) = chat_then_edit("seal-summary");
    let seal = p
        .seals()
        .into_iter()
        .find(|s| s["spec_id"] == id.as_str())
        .expect("the hook sealed into the auto spec");
    assert_eq!(seal["summary"], format!("auto: Edit {APP}"), "{seal:#?}");
}

/// Guard (passes on HEAD): with two paths in one call, the summary still
/// names the tool and every path.
#[test]
fn g270_auto_seal_summary_names_several_paths() {
    let p = Project::new("seal-two");
    p.write("b.txt", "b\n");
    p.git_ok(&["add", "b.txt"]);
    p.git_ok(&["commit", "-q", "--no-verify", "-m", "b"]);
    p.prompt(PROMPT);
    let cmd = format!("printf x >> {APP} && printf y >> b.txt");
    let extra = |resp: bool| {
        let mut v = json!({"tool_name": "Bash", "tool_use_id": "toolu_270_b",
                           "tool_input": {"command": cmd}});
        if resp {
            v["tool_response"] = json!({"stdout": "", "stderr": "", "interrupted": false});
        }
        v
    };
    p.fire("PreToolUse", Some("Bash"), extra(false));
    std::thread::sleep(std::time::Duration::from_millis(30));
    p.write(APP, "one\nx\n");
    p.write("b.txt", "b\ny\n");
    std::thread::sleep(std::time::Duration::from_millis(30));
    p.fire("PostToolUse", Some("Bash"), extra(true));
    let sums: Vec<String> = p
        .seals()
        .iter()
        .filter(|s| s["agent"]["id"] != "writ-bridge")
        .filter_map(|s| s["summary"].as_str().map(str::to_string))
        .collect();
    assert!(
        sums.iter()
            .any(|s| s.starts_with("auto: Bash") && s.contains(APP) && s.contains("b.txt")),
        "{sums:?}"
    );
}

/// Guard (passes on HEAD): the positional summary and `--id --title` still
/// create specs with those titles.
#[test]
fn g270_spec_add_positional_and_title_still_work() {
    let p = Project::new("add-pos");
    p.ok(&["spec", "add", "health check line"]);
    p.ok(&["spec", "add", "--id", "y270", "--title", "titled"]);
    let specs = p.specs();
    assert!(
        specs.iter().any(|s| s["title"] == "health check line"),
        "{specs:#?}"
    );
    assert!(
        specs
            .iter()
            .any(|s| s["id"] == "y270" && s["title"] == "titled"),
        "{specs:#?}"
    );
}
