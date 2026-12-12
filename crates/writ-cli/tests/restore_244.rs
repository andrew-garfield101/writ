//! Sprint 11 (0.4.7) item 3, finding 244: restore one file from one seal.
//! Assertions written before the code (retro rule 1); failing tests are
//! `#[ignore]`d with the finding number until Amis lands item 3.
//!
//! Ruling (CC, sprint 10 log): the recovery a refusal needs is one file from
//! one seal. `writ restore <seal> --paths <file>...` restores only those
//! paths, and the hook's refusal text names it: "to get their version back:
//! writ restore <seal> --paths <path>". Exit: the S3 refusal break is
//! recoverable with that one line and the walker's own work is still in the
//! working tree afterwards (the walker merges by hand; writ does not merge
//! for them).
//!
//! The refusal is produced as in doctor_047.rs, through the PostToolUse hook
//! commands `writ init -y` registers: bravo's edit seals "line 30 B" into
//! shared.txt; alpha writes it from a stale read that drops the line and
//! alpha's hook seal is refused. "The walker's own work" here is a file
//! alpha wrote that the seal never had (routes.txt) and an edit to a file
//! bravo's seal also recorded (README.md): restoring shared.txt alone must
//! leave both as they are on disk.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::{json, Value};

const ALPHA: &str = "alpha"; // the refused writer
const BRAVO: &str = "bravo"; // whose sealed line the stale write drops
const PATH: &str = "shared.txt";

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
            std::env::temp_dir().join(format!("writ-r244-{tag}-{}-{nanos}", std::process::id()));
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

    fn sh(&self, who: Who, line: &str) -> Output {
        self.cmd("sh", who).arg("-c").arg(line).output().unwrap()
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

    fn spec(&self, id: &str, agent: &str) {
        let who = Who::Agent(agent);
        self.ok(
            who,
            &["spec", "add", "--id", id, "--title", &format!("spec {id}")],
        );
        self.ok(who, &["spec", "claim", id, "--agent", agent]);
    }

    fn hook_commands(&self, tool: &str) -> Vec<String> {
        let s: Value =
            serde_json::from_str(&self.read(".claude/settings.json")).expect("settings.json");
        let mut out = vec![];
        for e in s["hooks"]["PostToolUse"].as_array().into_iter().flatten() {
            if !matcher_covers(e.get("matcher").and_then(Value::as_str), tool) {
                continue;
            }
            for h in e["hooks"].as_array().into_iter().flatten() {
                if let Some(c) = h["command"].as_str().filter(|c| c.contains("writ")) {
                    out.push(c.to_string());
                }
            }
        }
        assert!(!out.is_empty(), "no writ PostToolUse hook covers {tool}");
        out
    }

    /// One edit tool call by `agent`: PostToolUse with the documented stdin.
    /// Returns what the hooks handed back to the agent (one line or none).
    fn edit(&self, agent: &str, session: &str, tool: &str) -> Vec<String> {
        let abs = self.path(PATH).display().to_string();
        let input = match tool {
            "Write" => json!({"file_path": abs, "content": "x"}),
            _ => json!({"file_path": abs, "old_string": "a", "new_string": "b"}),
        };
        let stdin = json!({
            "session_id": session,
            "transcript_path": format!("/tmp/claude-fixture/{session}.jsonl"),
            "cwd": self.root.display().to_string(),
            "permission_mode": "default",
            "hook_event_name": "PostToolUse",
            "tool_name": tool,
            "tool_input": input,
            "tool_response": {"filePath": abs, "success": true},
        });
        let mut told = vec![];
        for c in self.hook_commands(tool) {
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

    fn doctor_json(&self) -> (Value, Option<i32>) {
        let out = self.writ(Who::Person, &["doctor", "--format", "json"]);
        let v = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("doctor is not JSON ({e}):\n{}", text(&out)));
        (v, out.status.code())
    }

    fn hook_refused_records(&self) -> Vec<Value> {
        self.read(".writ/hooks.log")
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|r| r["outcome"] == "refused" && r["path"] == PATH)
            .collect()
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

/// bravo's sealed version (line 30 B), alpha's stale write (line 2 A, no
/// line 30 B), and the merge of the two.
fn bravo_version() -> String {
    numbered(40, &[(30, "B")])
}
fn alpha_stale() -> String {
    numbered(40, &[(2, "A")])
}

const README_BRAVO: &str = "# fixture\n\nbravo's note\n";
const README_WALKER: &str = "# fixture\n\nbravo's note\n\nwalker's note\n";
const ROUTES: &str = "GET /version\n";

/// bravo's seal records shared.txt (line 30 B) and README.md; alpha (the
/// walker's agent) then writes routes.txt and a README line of its own, and
/// writes shared.txt from a stale read; alpha's hook seal of shared.txt is
/// refused. Returns the project, bravo's seal id and the hook's line.
fn refused(tag: &str) -> (Project, String, String) {
    let p = Project::new(tag);
    p.spec("sb", BRAVO);
    p.write(PATH, &bravo_version());
    p.write("README.md", README_BRAVO);
    p.ok(
        Who::Agent(BRAVO),
        &[
            "seal",
            "-s",
            "bravo work",
            "--agent",
            BRAVO,
            "--spec",
            "sb",
            "--paths",
            &format!("{PATH},README.md"),
        ],
    );
    let seal = p.seals()[0]["id"].as_str().unwrap().to_string();
    p.write("routes.txt", ROUTES);
    p.write("README.md", README_WALKER);
    p.write(PATH, &alpha_stale());
    let told = p.edit(ALPHA, "sess-a", "Write");
    assert_eq!(told.len(), 1, "fixture: alpha's hook seal is refused");
    assert_eq!(p.hook_refused_records().len(), 1, "fixture: hooks.log");
    (p, seal, told.into_iter().next().unwrap())
}

fn restore_paths(p: &Project, seal: &str, paths: &[&str]) -> Output {
    let mut args = vec!["restore", seal, "--paths"];
    args.extend_from_slice(paths);
    args.push("--force");
    p.writ(Who::Person, &args)
}

/// The walker's own work is untouched.
fn assert_walker_work_kept(p: &Project, what: &str) {
    assert_eq!(p.read("routes.txt"), ROUTES, "{what}: routes.txt kept");
    assert_eq!(
        p.read("README.md"),
        README_WALKER,
        "{what}: README.md (also in the seal, not named) kept as on disk"
    );
}

#[test]
#[ignore = "finding 244: writ restore has no --paths (0.4.7 item 3, Amis)"]
fn f244_restore_paths_restores_only_the_named_path_from_the_seal() {
    let (p, seal, _) = refused("only");
    let out = restore_paths(&p, &seal[..12], &[PATH]);
    assert!(
        out.status.success(),
        "244: writ restore <seal> --paths {PATH} runs (rc {:?}):\n{}",
        out.status.code(),
        text(&out)
    );
    assert_eq!(
        p.read(PATH),
        bravo_version(),
        "244: {PATH} is bravo's sealed version again"
    );
    assert_walker_work_kept(&p, "244");
    // Recovered: the path matches its seal, so the refusal no longer stands.
    let (v, _) = p.doctor_json();
    let left: Vec<&Value> = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| {
            f["paths"]
                .as_array()
                .is_some_and(|ps| ps.iter().any(|x| x == PATH))
        })
        .collect();
    assert!(
        left.is_empty(),
        "244: no finding names {PATH} after the restore: {left:?}"
    );
    // A restore of one path is not a seal and moves no spec.
    assert_eq!(p.seals()[0]["id"], seal.as_str(), "244: no new seal");
}

#[test]
#[ignore = "finding 244: the refusal does not name writ restore --paths (0.4.7 item 3, Amis)"]
fn f244_hook_refusal_names_the_one_file_restore_and_it_works_pasted() {
    let (p, seal, told) = refused("told");
    let want = format!(
        "to get their version back: writ restore {} --paths {PATH}",
        &seal[..12]
    );
    assert!(
        told.contains(&want),
        "244: the hook's refusal line names {want:?}: {told}"
    );
    let detail = p.hook_refused_records()[0]["detail"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        detail.contains(&want),
        "244: hooks.log's refused detail names it too: {detail}"
    );
    // The line works when a person pastes it (without --force: no prompt
    // when stdin is not a terminal, or the line carries what it needs).
    let line = want.trim_start_matches("to get their version back: ");
    let out = p.sh(Who::Person, line);
    assert!(
        out.status.success(),
        "244: the named line runs as printed: {line}\n{}",
        text(&out)
    );
    assert_eq!(p.read(PATH), bravo_version(), "244: {PATH} restored");
    assert_walker_work_kept(&p, "244 pasted");
}

#[test]
#[ignore = "finding 244: writ restore has no --paths (0.4.7 item 3, Amis)"]
fn f244_restore_paths_takes_several_paths_and_leaves_the_rest() {
    let (p, seal, _) = refused("several");
    let out = restore_paths(&p, &seal[..12], &[PATH, "README.md"]);
    assert!(
        out.status.success(),
        "244: two paths (rc {:?}):\n{}",
        out.status.code(),
        text(&out)
    );
    assert_eq!(p.read(PATH), bravo_version(), "244: {PATH} restored");
    assert_eq!(p.read("README.md"), README_BRAVO, "244: README.md restored");
    assert_eq!(p.read("routes.txt"), ROUTES, "244: routes.txt untouched");
}

/// Guard (passes on 912b376 and must keep passing): plain `writ restore
/// <seal>` still restores every path the seal recorded.
#[test]
fn g244_plain_restore_still_restores_every_sealed_path() {
    let (p, seal, _) = refused("plain");
    let out = p.writ(Who::Person, &["restore", &seal[..12], "--force"]);
    assert!(out.status.success(), "plain restore: {}", text(&out));
    assert_eq!(p.read(PATH), bravo_version(), "{PATH} restored");
    assert_eq!(p.read("README.md"), README_BRAVO, "README.md restored");
}
