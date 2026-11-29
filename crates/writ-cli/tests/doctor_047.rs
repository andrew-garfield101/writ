//! Sprint 11 (0.4.7) item 1, findings 241 and 247: a standing hook refusal is
//! its own doctor finding. Assertions written before the code (retro rule 1);
//! each failing test is `#[ignore]`d with its finding number until Amis lands
//! item 1, then the ignore comes off and the test is the claim's check.
//!
//! Ruling (CC, sprint 10 log, "CC rulings on S3 persona run 1"): a refusal
//! recorded in hooks.log or security/events.jsonl for a path that is still
//! unsealed becomes its own finding, `seal_refused`, yellow, who = the writer
//! or a human, fix = the refusal's own line (merge their lines back and seal,
//! or `writ seal --allow-removals` to record the removal on purpose), and
//! `left_out` is not emitted for that path while the refusal stands. Running
//! that fix clears the finding in one step; a later successful seal of the
//! path by anyone clears it. 247: a writer whose only seal was refused is
//! not counted as a live claim in the `watch` info line.
//!
//! How the refusal is produced: exactly as Claude Code produces it. The test
//! runs `writ init -y`, reads `.claude/settings.json`, and runs each writ
//! PostToolUse hook command with `sh -c` and the documented stdin (the
//! harness of auto_seal_states.rs, trimmed). bravo's edit seals "line 30 B"
//! into shared.txt; alpha then writes shared.txt from a stale read that drops
//! it, and alpha's hook seal is refused. That is the shape of
//! `evidence/0.4.6-usability/S3-persona-1/probe-241/repro.sh` with named
//! identities so the assertions can name the writer and the owner.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::{json, Value};

const ALPHA: &str = "alpha"; // the refused writer
const BRAVO: &str = "bravo"; // whose sealed line the stale write drops
const CAROL: &str = "carol"; // a third identity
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
            std::env::temp_dir().join(format!("writ-d047-{tag}-{}-{nanos}", std::process::id()));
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

    fn doctor_text(&self) -> String {
        text(&self.writ(Who::Person, &["doctor"]))
    }

    fn hook_refused_records(&self) -> Vec<Value> {
        self.read(".writ/hooks.log")
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|r| r["outcome"] == "refused" && r["path"] == PATH)
            .collect()
    }

    fn refused_events(&self) -> Vec<Value> {
        self.read(".writ/security/events.jsonl")
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|e| e["event_type"] == "seal_refused")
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
fn merged() -> String {
    numbered(40, &[(2, "A"), (30, "B")])
}

/// Whether bravo's spec is finished before alpha's stale write.
#[derive(Clone, Copy, PartialEq)]
enum Bravo {
    /// The repro's shape: the first session finished (its auto spec closed
    /// at SessionEnd); on 0.4.6 doctor reports the path as left_out.
    Done,
    /// bravo still holds its claim (two live claims, the 247 shape).
    Live,
}

/// The refusal, as the hook produces it. bravo claims `sb` and its edit
/// seals line 30 B; alpha holds no claim (as the repro's second session),
/// writes from a stale read, and its hook seal is refused. Returns the
/// project and the one line the hook handed back to alpha.
fn refused(tag: &str) -> (Project, String) {
    refused_with(tag, Bravo::Done)
}

fn refused_with(tag: &str, bravo: Bravo) -> (Project, String) {
    let p = Project::new(tag);
    p.spec("sb", BRAVO);
    p.write(PATH, &bravo_version());
    let told = p.edit(BRAVO, "sess-b", "Edit");
    assert!(told.is_empty(), "fixture: bravo's edit seals: {told:?}");
    assert_eq!(p.seals()[0]["agent"]["id"], BRAVO, "fixture: bravo sealed");
    if bravo == Bravo::Done {
        p.ok(
            Who::Agent(BRAVO),
            &["spec", "done", "sb", "--agent", BRAVO, "--no-seal"],
        );
    }
    p.write(PATH, &alpha_stale());
    let told = p.edit(ALPHA, "sess-a", "Write");
    assert_eq!(told.len(), 1, "fixture: alpha's hook seal is refused");
    // The fixture is the 241 state: the refusal is recorded in both places
    // the ruling names, and the stale write is on disk, unsealed.
    assert_eq!(p.hook_refused_records().len(), 1, "fixture: hooks.log");
    assert!(
        p.refused_events().iter().any(|e| e["agent_id"] == ALPHA),
        "fixture: events.jsonl"
    );
    assert_eq!(p.read(PATH), alpha_stale(), "fixture: the write is on disk");
    (p, told.into_iter().next().unwrap())
}

fn findings<'a>(v: &'a Value, check: &str) -> Vec<&'a Value> {
    v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["check"] == check)
        .collect()
}

fn names_path(f: &Value) -> bool {
    f["paths"]
        .as_array()
        .is_some_and(|ps| ps.iter().any(|x| x == PATH))
}

/// The one `seal_refused` finding for shared.txt, with the 241 contract.
fn assert_seal_refused(v: &Value) -> String {
    let refused: Vec<&Value> = findings(v, "seal_refused")
        .into_iter()
        .filter(|f| names_path(f))
        .collect();
    assert_eq!(
        refused.len(),
        1,
        "241: one seal_refused finding for {PATH}; doctor checks seen: {:?}\n{v:#}",
        v["findings"]
            .as_array()
            .map(|a| a.iter().map(|f| f["check"].clone()).collect::<Vec<_>>())
    );
    let f = refused[0];
    assert_eq!(f["severity"], "yellow", "241: yellow: {f}");
    let msg = f["message"].as_str().unwrap_or_default();
    for want in [BRAVO, "sb", ALPHA] {
        assert!(msg.contains(want), "241: message names {want:?}: {msg}");
    }
    assert!(
        msg.contains("refused") && msg.to_lowercase().contains("merge"),
        "241: message says the seal was refused and names the merge way out: {msg}"
    );
    let fix = f["fix_command"]
        .as_str()
        .unwrap_or_else(|| panic!("241: a fix is printed (the refusal's own line): {f}"));
    assert!(
        fix.contains("writ seal") && fix.contains(&format!("--allow-removals {PATH}")),
        "241: the fix is the refusal's own line: {fix}"
    );
    assert!(!fix.contains("--force"), "never --force: {fix}");
    // Who = the writer or a human: printed, but not for any agent.
    assert_eq!(f["needs_human"], false, "241: a fix is printed: {f}");
    assert_eq!(
        f["anyone_may_fix"], false,
        "241: who is the writer or a human, not any agent: {f}"
    );
    fix.to_string()
}

/// 241's loop: no finding about shared.txt offers the seal writ refuses (a
/// seal of the path without --allow-removals), and no left_out for it.
fn assert_no_refused_seal_offered(v: &Value) {
    let left: Vec<&Value> = findings(v, "left_out")
        .into_iter()
        .filter(|f| names_path(f))
        .collect();
    assert!(
        left.is_empty(),
        "241: no left_out for {PATH} while the refusal stands: {left:?}"
    );
    for f in v["findings"].as_array().into_iter().flatten() {
        let fix = f["fix_command"].as_str().unwrap_or_default();
        assert!(
            !(names_path(f) && fix.contains("writ seal") && !fix.contains("--allow-removals")),
            "241: a finding offers the seal writ refuses: {f}"
        );
    }
    let next = v["next_action"].as_str().unwrap_or_default();
    assert!(
        !(next.contains("writ seal") && next.contains(PATH) && !next.contains("--allow-removals")),
        "241: next is the seal writ refuses: {next}"
    );
}

/// The finding is gone for the path: no seal_refused, no left_out, nothing.
fn assert_cleared(v: &Value, what: &str) {
    let left: Vec<&Value> = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| names_path(f))
        .collect();
    assert!(
        left.is_empty(),
        "{what}: a finding still names {PATH}: {left:?}"
    );
    assert!(
        findings(v, "seal_refused").is_empty(),
        "{what}: seal_refused remains: {v:#}"
    );
}

fn live_claim_lines(v: &Value) -> Vec<String> {
    v["info"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|l| l.contains("live claims"))
        .map(str::to_string)
        .collect()
}

// ── (i) doctor names the refusal ───────────────────────────────────────

#[test]
#[ignore = "finding 241: no seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_standing_hook_refusal_is_a_seal_refused_finding_not_left_out() {
    // The owner still holding its claim does not change the finding.
    let (live, _) = refused_with("i-json-live", Bravo::Live);
    let (v, _) = live.doctor_json();
    assert_seal_refused(&v);
    assert_no_refused_seal_offered(&v);
    // The repro's shape (the owner's spec finished).
    let (p, _) = refused("i-json");
    let (v, _) = p.doctor_json();
    assert_seal_refused(&v);
    assert_no_refused_seal_offered(&v);
    assert!(
        v["checks_run"]
            .as_array()
            .is_some_and(|c| c.iter().any(|x| x == "seal_refused")),
        "241: seal_refused is in checks_run: {}",
        v["checks_run"]
    );
    // A second doctor says the same (the persona's loop was the second run).
    let (again, _) = p.doctor_json();
    assert_seal_refused(&again);
    assert_no_refused_seal_offered(&again);
}

#[test]
#[ignore = "finding 241: no seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_the_finding_fix_is_the_refusal_line_the_hook_handed_back() {
    let (p, told) = refused("i-same-line");
    let (v, _) = p.doctor_json();
    let fix = assert_seal_refused(&v);
    // The hook's line ends "fix: <command>"; doctor's fix is that command
    // (one source, so the two never disagree).
    let hook_fix = told
        .rsplit_once("fix: ")
        .map(|(_, c)| c.trim().to_string())
        .unwrap_or_else(|| panic!("hook line has a fix: {told}"));
    assert_eq!(fix, hook_fix, "241: doctor's fix is the refusal's own line");
}

#[test]
#[ignore = "finding 241: no seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_human_doctor_text_names_the_refusal_both_ways_out_and_who() {
    let (p, _) = refused("i-text");
    let out = p.doctor_text();
    assert!(
        out.contains("seal_refused"),
        "241: text names the check:\n{out}"
    );
    assert!(
        out.contains(BRAVO) && out.contains(ALPHA),
        "241: text names the writer and the owner:\n{out}"
    );
    assert!(
        out.contains(&format!("--allow-removals {PATH}")),
        "241: text prints the refusal's own fix:\n{out}"
    );
    assert!(
        !out.contains("left_out"),
        "241: no left_out while the refusal stands:\n{out}"
    );
    assert!(
        !out.contains(writ_core::doctor::WHO_ANYONE),
        "241: the fix is not offered to any agent:\n{out}"
    );
    // The human `next:` line is not the refused seal.
    let next = out
        .lines()
        .find(|l| l.starts_with("next:"))
        .unwrap_or_default();
    assert!(
        !(next.contains("writ seal") && !next.contains("--allow-removals")),
        "241: next is the seal writ refuses: {next}"
    );
}

#[test]
#[ignore = "finding 241: no seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_refusal_in_events_jsonl_alone_still_stands() {
    // The ruling's source is hooks.log OR security/events.jsonl: a rotated
    // or truncated hooks.log does not hide a refusal events.jsonl records.
    let (p, _) = refused("i-events");
    p.write(".writ/hooks.log", "");
    let (v, _) = p.doctor_json();
    assert_seal_refused(&v);
    assert_no_refused_seal_offered(&v);
}

/// Guard (passes on 0.4.6 and must keep passing): a refusal the writer
/// already undid (the file is back to bravo's sealed version, nothing
/// unsealed) is not a finding. "Still unsealed" is part of the rule.
#[test]
fn g241_refusal_undone_by_the_writer_is_no_finding() {
    let (p, _) = refused("i-undone");
    p.write(PATH, &bravo_version());
    let (v, _) = p.doctor_json();
    assert_cleared(&v, "undone");
}

// ── (ii) running the fix clears it in one step ─────────────────────────

fn run_fix_and_check(tag: &str, who: Who) {
    let (p, _) = refused(tag);
    let (v, _) = p.doctor_json();
    let fix = assert_seal_refused(&v);
    let before = p.seals().len();
    let out = p.sh(who, &fix);
    assert!(
        out.status.success(),
        "241: the printed fix runs as {who:?} (rc {:?}):\n{fix}\n{}",
        out.status.code(),
        text(&out)
    );
    let seals = p.seals();
    assert_eq!(seals.len(), before + 1, "241: the fix seals once");
    assert!(
        seals[0]["changes"]
            .as_array()
            .is_some_and(|c| c.iter().any(|x| x["path"] == PATH)),
        "241: the new seal records {PATH}: {}",
        seals[0]
    );
    assert_eq!(
        p.read(PATH),
        alpha_stale(),
        "the fix records the removal; it does not rewrite the file"
    );
    let (after, rc) = p.doctor_json();
    assert_cleared(&after, "241 after the fix");
    assert!(
        rc == Some(0) || findings(&after, "seal_refused").is_empty(),
        "241: doctor after the fix: rc {rc:?}"
    );
}

#[test]
#[ignore = "finding 241: no seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_running_the_fix_as_a_person_clears_the_finding_in_one_step() {
    run_fix_and_check("ii-person", Who::Person);
}

#[test]
#[ignore = "finding 241: no seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_running_the_fix_as_the_writer_clears_the_finding_in_one_step() {
    run_fix_and_check("ii-writer", Who::Agent(ALPHA));
}

// ── (iii) a later successful seal by anyone clears it ──────────────────

#[test]
#[ignore = "finding 241: no seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_writer_merges_bravos_lines_back_and_its_next_edit_seals_and_clears_it() {
    let (p, _) = refused("iii-merge");
    assert_seal_refused(&p.doctor_json().0);
    p.write(PATH, &merged());
    let told = p.edit(ALPHA, "sess-a", "Edit");
    assert!(told.is_empty(), "the merged edit seals: {told:?}");
    assert_eq!(p.seals()[0]["agent"]["id"], ALPHA, "alpha sealed the merge");
    assert_cleared(&p.doctor_json().0, "241 after the merge seal");
}

#[test]
#[ignore = "finding 241: no seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_a_third_identity_sealing_the_path_clears_it_without_the_fix() {
    let (p, _) = refused("iii-carol");
    assert_seal_refused(&p.doctor_json().0);
    p.spec("sc", CAROL);
    p.write(PATH, &merged());
    p.ok(
        Who::Agent(CAROL),
        &[
            "seal", "-s", "merge", "--agent", CAROL, "--spec", "sc", "--paths", PATH,
        ],
    );
    assert_cleared(&p.doctor_json().0, "241 after carol's seal");
}

// ── (iv) 247: the refused writer is not a live claim in the watch line ──

#[test]
#[ignore = "finding 247: watch info line counts a writer whose only seal was refused (0.4.7 item 1, Amis)"]
fn f247_writer_whose_only_seal_was_refused_is_not_counted_as_a_live_claim() {
    let (p, _) = refused_with("iv-watch", Bravo::Live);
    // Precondition: alpha holds an open auto spec with 0 seals (the hook
    // claimed it for the refused seal) and bravo holds a live claim.
    let specs: Value = serde_json::from_slice(
        &p.writ(Who::Person, &["spec", "status", "--format", "json"])
            .stdout,
    )
    .unwrap();
    let alpha_specs: Vec<&Value> = specs
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["claimed_by"] == ALPHA)
        .collect();
    assert!(
        !alpha_specs.is_empty(),
        "fixture: alpha holds a claim after its refused seal: {specs:#}"
    );
    assert!(
        !p.seals().iter().any(|s| s["agent"]["id"] == ALPHA),
        "fixture: alpha has no seal"
    );
    let (v, _) = p.doctor_json();
    for line in live_claim_lines(&v) {
        assert!(
            !line.contains(ALPHA),
            "247: alpha's only seal was refused; it is not a live claim: {line}"
        );
    }
}

/// Guard (passes on 0.4.6 and must keep passing): once the writer has a
/// seal that landed, it is a live claim like any other, so the 247 change
/// does not drop writers who merely had a refusal once.
#[test]
fn g247_writer_with_a_landed_seal_is_counted_as_a_live_claim() {
    let (p, _) = refused_with("iv-guard", Bravo::Live);
    p.write(PATH, &merged());
    assert!(p.edit(ALPHA, "sess-a", "Edit").is_empty(), "merge seals");
    let (v, _) = p.doctor_json();
    let lines = live_claim_lines(&v);
    assert!(
        lines.iter().any(|l| l.contains(ALPHA) && l.contains(BRAVO)),
        "two identities with landed seals and live claims are named: {:?}\n{v:#}",
        v["info"]
    );
}

// ── Own lines refusal (CC ruling 2026-11-29: in item 1's scope) ────────

/// The own lines shape (finding 102 through the hook, finding 144's rule):
/// alpha's hook seals two lines it inserted under its spec `sa`; bravo then
/// seals an edit of line 30 on the same file and keeps its claim; alpha
/// writes a version that keeps bravo's line, lacks its own two lines and
/// carries a line no seal knows. Another agent worked on the path since
/// alpha's seal, so the hook does not take the 144 path and refuses ("it
/// drops 2 line(s) your spec sealed earlier (agent bravo worked on it
/// since)"). The fixture then removes the refusal's events.jsonl record so
/// hooks.log is the only source doctor can read. (With bravo's spec done,
/// writ does not count bravo as having worked on it since, and the hook
/// seals alpha's write with the removal recorded: no refusal.)
fn own_refused(tag: &str) -> (Project, String) {
    let p = Project::new(tag);
    p.spec("sa", ALPHA);
    let with_alpha = numbered(40, &[]).replacen("line 5\n", "line 5\nalpha one\nalpha two\n", 1);
    p.write(PATH, &with_alpha);
    assert!(
        p.edit(ALPHA, "sess-a", "Edit").is_empty(),
        "fixture: alpha's first edit seals"
    );
    p.spec("sb", BRAVO);
    p.write(PATH, &with_alpha.replacen("line 30\n", "line 30 B\n", 1));
    assert!(
        p.edit(BRAVO, "sess-b", "Edit").is_empty(),
        "fixture: bravo's edit seals"
    );
    p.write(PATH, &format!("{}foreign tail\n", bravo_version()));
    let told = p.edit(ALPHA, "sess-a", "Write");
    assert_eq!(
        told.len(),
        1,
        "fixture: alpha's own line removal is refused"
    );
    assert!(
        told[0].contains("your spec sealed earlier"),
        "fixture: the own lines refusal, not the foreign one: {told:?}"
    );
    assert_eq!(p.hook_refused_records().len(), 1, "fixture: hooks.log");
    // On 8c21c6d the own lines refusal IS in events.jsonl too (the seal
    // path records every refusal). Strip it, so this test holds doctor to
    // hooks.log as a source on its own (CC's ruling: hooks.log is the source
    // for this shape).
    assert!(
        p.refused_events().iter().any(|e| e["agent_id"] == ALPHA),
        "fixture: events.jsonl records the own lines refusal"
    );
    let kept: String = p
        .read(".writ/security/events.jsonl")
        .lines()
        .filter(|l| !l.contains("\"seal_refused\""))
        .map(|l| format!("{l}\n"))
        .collect();
    p.write(".writ/security/events.jsonl", &kept);
    assert!(
        p.refused_events().is_empty(),
        "fixture: hooks.log is the only source"
    );
    (p, told.into_iter().next().unwrap())
}

#[test]
#[ignore = "finding 241: own lines refusal is not a seal_refused doctor finding yet (0.4.7 item 1, Amis)"]
fn f241_own_lines_hook_refusal_is_a_seal_refused_finding_from_hooks_log() {
    let (p, told) = own_refused("own");
    let (v, _) = p.doctor_json();
    let refused: Vec<&Value> = findings(&v, "seal_refused")
        .into_iter()
        .filter(|f| names_path(f))
        .collect();
    assert_eq!(
        refused.len(),
        1,
        "241 (own lines): one seal_refused finding for {PATH}; doctor checks seen: {:?}\n{v:#}",
        v["findings"]
            .as_array()
            .map(|a| a.iter().map(|f| f["check"].clone()).collect::<Vec<_>>())
    );
    let f = refused[0];
    assert_eq!(f["severity"], "yellow", "{f}");
    let msg = f["message"].as_str().unwrap_or_default();
    assert!(
        msg.contains(ALPHA) && msg.contains("sa") && msg.contains("refused"),
        "241 (own lines): message names the writer, its spec and the refusal: {msg}"
    );
    let hook_fix = told
        .rsplit_once("fix: ")
        .map(|(_, c)| c.trim().to_string())
        .unwrap_or_else(|| panic!("hook line has a fix: {told}"));
    assert_eq!(
        f["fix_command"].as_str(),
        Some(hook_fix.as_str()),
        "241 (own lines): doctor's fix is the refusal's own line"
    );
    assert!(
        hook_fix.contains(&format!("--allow-removals {PATH}")),
        "{hook_fix}"
    );
    assert_eq!(f["needs_human"], false, "{f}");
    assert_eq!(
        f["anyone_may_fix"], false,
        "who is the writer or a human: {f}"
    );
    assert_no_refused_seal_offered(&v);
    // Running it clears the finding in one step.
    let out = p.sh(Who::Person, &hook_fix);
    assert!(out.status.success(), "the fix runs: {}", text(&out));
    assert_cleared(&p.doctor_json().0, "241 (own lines) after the fix");
}
