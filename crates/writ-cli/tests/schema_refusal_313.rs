//! Findings 313 and 314 (Bri's schema skew probe, evidence/0.4.8-schema-skew):
//! a hook whose writ cannot read the store (schema newer than the binary)
//! exited 0 with nothing on stdout or stderr, so the edit stayed unsealed
//! and the agent was never told (313); and doctor on the newer writ said
//! "fast checks clean" and `next: nothing to do` while hooks.log held the
//! error records and the edit was unsealed (314).
//!
//! The rules: the hook's one line to the agent names the schema and the
//! fix, and its hooks.log record says so (313); doctor raises a red
//! version_skew finding for error records newer than the last seal whose
//! detail is a schema refusal, naming the writ, the store's schema, the
//! edits and the fix, for a human; neither the headline nor `next` reads
//! clean while it stands (314).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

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

fn combined(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

impl Project {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-f313-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "writ-test"]);
        p.git(&["config", "user.email", "writ-test@localhost"]);
        fs::write(p.root.join(".gitignore"), ".writ/\n").unwrap();
        fs::write(p.root.join(".writignore"), ".writ\n.git\n").unwrap();
        fs::write(p.root.join("app.txt"), "one\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok(&["init", "-y", "--bare"]);
        p.ok(&["spec", "add", "--id", "work", "--title", "work", "--claim"]);
        fs::write(p.root.join("app.txt"), "one\ntwo\n").unwrap();
        p.ok(&[
            "seal",
            "-s",
            "two",
            "--agent",
            "colleague",
            "--spec",
            "work",
            "--paths",
            "app.txt",
        ]);
        p
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}:\n{}", combined(&out));
    }

    fn writ_in(&self, args: &[&str], stdin: Option<&str>) -> Output {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_writ"))
            .args(args)
            .current_dir(&self.root)
            .env("WRIT_AGENT_ID", "colleague")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("WRIT_FORMAT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.unwrap_or_default().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.writ_in(args, None);
        let text = combined(&out);
        assert!(out.status.success(), "writ {args:?}:\n{text}");
        text
    }

    fn writ_dir(&self) -> PathBuf {
        self.root.join(".writ")
    }

    /// Raise the store's schema to `v` by editing version.toml.
    fn set_schema(&self, v: u32) {
        let path = self.writ_dir().join("version.toml");
        let text = fs::read_to_string(&path).unwrap();
        let out: Vec<String> = text
            .lines()
            .map(|l| {
                if l.starts_with("schema_version") {
                    format!("schema_version = {v}")
                } else {
                    l.to_string()
                }
            })
            .collect();
        fs::write(&path, out.join("\n") + "\n").unwrap();
    }

    fn hooks_log(&self) -> Vec<Value> {
        fs::read_to_string(self.writ_dir().join("hooks.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}

/// The schema this binary supports, read from its own refusal text.
fn max_schema(p: &Project) -> u32 {
    p.set_schema(99);
    let out = p.writ_in(&["status"], None);
    let text = combined(&out);
    p.set_schema(4);
    let tail = text
        .split("supports up to v")
        .nth(1)
        .unwrap_or_else(|| panic!("no refusal text:\n{text}"));
    tail.trim_end_matches(|c: char| !c.is_ascii_digit())
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap()
}

fn post_tool_use(root: &Path, rel: &str) -> String {
    json!({
        "session_id": "55555555-5555-4555-8555-555555555555",
        "hook_event_name": "PostToolUse",
        "cwd": root.display().to_string(),
        "tool_name": "Edit",
        "tool_use_id": "toolu_skew",
        "tool_input": {"file_path": root.join(rel).display().to_string()},
    })
    .to_string()
}

#[test]
fn f313_the_hook_tells_the_agent_when_it_cannot_read_the_store() {
    let p = Project::new("hook");
    let newer = max_schema(&p) + 1;
    p.set_schema(newer);
    fs::write(p.root.join("app.txt"), "one\ntwo\nthree\n").unwrap();
    let out = p.writ_in(&["hook"], Some(&post_tool_use(&p.root, "app.txt")));
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "hooks always exit 0:\n{}",
        combined(&out)
    );
    let msg: Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("313: one JSON line for the agent ({e}):\n{stdout:?}"));
    let line = msg["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_else(|| panic!("313: additionalContext for the agent: {msg:#}"));
    assert!(
        line.contains(&format!("schema v{newer}")),
        "313: names the schema: {line}"
    );
    assert!(line.contains("app.txt"), "313: names the edit: {line}");
    assert!(
        line.to_lowercase().contains("upgrade"),
        "313: names the fix: {line}"
    );
    let err = p
        .hooks_log()
        .into_iter()
        .rev()
        .find(|r| r["outcome"] == "error")
        .expect("an error record");
    assert_eq!(err["refusal"], "schema", "313: the record says so: {err:#}");
    assert!(
        err["detail"]
            .as_str()
            .is_some_and(|d| d.contains(&format!("schema v{newer}"))),
        "{err:#}"
    );
    assert_eq!(
        err["path"], "app.txt",
        "313: the record names the edit: {err:#}"
    );
    assert!(
        err["writ_path"].is_string(),
        "313: the record names the binary: {err:#}"
    );
}

/// Bri's probe records (evidence/0.4.8-schema-skew/output.txt): a 0.4.7
/// hook on a v4 store, one PostToolUse Edit, at `ts`.
fn probe_records(ts: &str) -> String {
    [
        json!({"event":"PostToolUse","outcome":"start","session":"55555555-5555-4555-8555-555555555555","agent_id":null,"agent_type":null,"tool":"Edit","tool_use_id":"toolu_skew","ts":ts,"ms":0,"pid":36197}),
        json!({"event":"PostToolUse","outcome":"error","detail":"this repository uses writ schema v4; upgrade to a writ release supporting schema v4 or newer (this binary is writ 0.4.7 and supports up to v3)","ts":ts,"ms":0,"pid":36197}),
        json!({"event":"PostToolUse","outcome":"end","ts":ts,"ms":0,"pid":36197}),
    ]
    .iter()
    .map(|r| r.to_string() + "\n")
    .collect()
}

fn append_log(p: &Project, text: &str) {
    use std::io::Write;
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p.writ_dir().join("hooks.log"))
        .unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

#[test]
fn f314_doctor_names_a_hook_that_cannot_read_the_store() {
    let p = Project::new("doctor");
    let ts = (chrono::Utc::now() + chrono::Duration::seconds(2))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    fs::write(p.root.join("app.txt"), "one\ntwo\nthree\n").unwrap();
    append_log(&p, &probe_records(&ts));

    let out = p.writ_in(&["doctor"], None);
    let text = combined(&out);
    assert!(
        !text.contains("fast checks clean"),
        "314: the headline is not clean:\n{text}"
    );
    assert!(
        !text.contains("next: nothing to do"),
        "314: next is not nothing to do:\n{text}"
    );
    let out = p.writ_in(&["doctor", "--format", "json"], None);
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("doctor json ({e}):\n{}", combined(&out)));
    let f = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| {
            f["check"] == "version_skew"
                && f["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("cannot read this store"))
        })
        .unwrap_or_else(|| panic!("314: a version_skew finding: {v:#}"))
        .clone();
    let m = f["message"].as_str().unwrap();
    assert_eq!(f["severity"], "red", "{f:#}");
    for part in [
        "a hook ran writ 0.4.7 at ",
        "which cannot read this store (schema v4)",
        "1 edit(s) since ",
        "were not sealed: app.txt",
    ] {
        assert!(m.contains(part), "314: {part:?} in {m}");
    }
    assert!(
        f["anyone_may_fix"] == false,
        "314: the fix is for a human: {f:#}"
    );
    assert!(
        m.contains("the fix is for a human"),
        "314: the message says whose fix it is: {m}"
    );
}

/// Finding 319: with no installer to name (a hook writ at an unmanaged
/// path, as on a CI runner with no writ installed), the finding still says
/// the fix is for a human.
#[test]
fn f319_an_unknown_installer_still_says_the_fix_is_for_a_human() {
    let p = Project::new("unknown");
    let bin = p.root.join("tools");
    fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("writ");
    fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let ts = (chrono::Utc::now() + chrono::Duration::seconds(2))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    fs::write(p.root.join("app.txt"), "one\ntwo\nthree\n").unwrap();
    append_log(&p, &probe_records(&ts));
    let out = Command::new(env!("CARGO_BIN_EXE_writ"))
        .args(["doctor", "--format", "json"])
        .current_dir(&p.root)
        .env("WRIT_AGENT_ID", "colleague")
        .env("WRIT_BIN", &fake)
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("WRIT_FORMAT")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("doctor json ({e}):\n{}", combined(&out)));
    let f = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| {
            f["message"]
                .as_str()
                .is_some_and(|m| m.contains("cannot read this store"))
        })
        .unwrap_or_else(|| panic!("a schema refusal finding: {v:#}"))
        .clone();
    let m = f["message"].as_str().unwrap();
    assert!(
        m.contains("upgrade writ with the tool that installed it"),
        "fixture: the unknown installer branch: {m}"
    );
    assert!(
        m.contains("the fix is for a human"),
        "319: whose fix it is, with no command to print: {m}"
    );
    assert_eq!(f["severity"], "red", "{f:#}");
    assert!(f["anyone_may_fix"] == false, "{f:#}");
}

#[test]
fn f314_guard_a_refusal_older_than_the_last_seal_is_history() {
    let p = Project::new("old");
    append_log(&p, &probe_records("2020-01-01T00:00:00.000Z"));
    let out = p.writ_in(&["doctor", "--format", "json"], None);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        !v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["message"]
                .as_str()
                .is_some_and(|m| m.contains("cannot read this store"))),
        "a refusal before the last seal is not a finding: {v:#}"
    );
}
