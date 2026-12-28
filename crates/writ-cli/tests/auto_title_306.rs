//! Finding 306: an auto spec's title, and its first seal's summary, named
//! paths the seal left out. Djo's "auto: Stop 3 paths: CHANGELOG.md, ..."
//! held no CHANGELOG change. A Bash call rewrote a file with identical
//! bytes (a script regenerating it), so the window counted it as written,
//! the title named it, and the seal held only the files that changed.
//!
//! The rule: the auto spec title and the seal summary name only paths the
//! seal holds. The hook is fired the way Claude Code fires it (the 270
//! harness: the commands `writ init -y` registers, `sh -c`, the documented
//! stdin, the main agent).

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::{json, Value};

const SESSION: &str = "sess-306";
const APP: &str = "app.txt";
/// The file the Bash call rewrites with the same bytes.
const SAME: &str = "same.txt";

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
            std::env::temp_dir().join(format!("writ-f306-{tag}-{}-{nanos}", std::process::id()));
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
        p.write(SAME, "unchanged\n");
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

/// A Bash call that edits APP and rewrites SAME with identical bytes, with
/// no spec claimed, then Stop.
fn bash_rewrites_one_unchanged(tag: &str) -> Project {
    let p = Project::new(tag);
    let cmd = "./regen.sh";
    p.fire(
        "PreToolUse",
        Some("Bash"),
        json!({"tool_name": "Bash", "tool_use_id": "toolu_306", "tool_input": {"command": cmd}}),
    );
    std::thread::sleep(std::time::Duration::from_millis(20));
    p.write(APP, "one\ntwo\n");
    p.write(SAME, "unchanged\n");
    p.fire(
        "PostToolUse",
        Some("Bash"),
        json!({"tool_name": "Bash", "tool_use_id": "toolu_306", "tool_input": {"command": cmd},
               "tool_response": {"stdout": "", "stderr": "", "interrupted": false}}),
    );
    p.fire("Stop", None, json!({"stop_hook_active": false}));
    p
}

#[test]
fn f306_the_auto_title_and_summary_name_only_sealed_paths() {
    let p = bash_rewrites_one_unchanged("bash");
    let spec = p.auto_spec();
    let id = spec["id"].as_str().unwrap().to_string();
    let seals: Vec<Value> = p
        .seals()
        .into_iter()
        .filter(|s| s["spec_id"].as_str() == Some(id.as_str()))
        .collect();
    assert_eq!(seals.len(), 1, "one seal on the auto spec: {seals:#?}");
    let held: Vec<String> = seals[0]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        held,
        vec![APP.to_string()],
        "fixture: the seal holds only {APP}"
    );
    let title = spec["title"].as_str().unwrap_or_default();
    let summary = seals[0]["summary"].as_str().unwrap_or_default();
    assert!(title.contains(APP), "the title names {APP}: {title:?}");
    assert!(
        !title.contains(SAME),
        "306: the title never names {SAME}, which the seal does not hold: {title:?}"
    );
    assert!(
        !summary.contains(SAME),
        "306: the summary never names {SAME}: {summary:?}"
    );
}
