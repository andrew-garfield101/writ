//! Findings 226 and 227 (0.4.7 item 10). Assertions written before the
//! code (retro rule 1); failing tests are `#[ignore]`d with the number.
//!
//! 226 (Bri, run C on 0.4.6 freeze 1): a `seal_refused` record's `specs`
//! means the refuser's own spec for a hook refusal and the protected spec
//! for a hand refusal, so the receipt line "specs <id>" says two things.
//! Plan (Amis, approved 2026-12-13): `SealRefusedEvent` gains optional
//! `own_spec` and `protected_specs` (old records parse; `specs` stays);
//! foreign line refusals take `protected_specs` from their losses, own line
//! refusals list their own spec; the receipt prints "on <own_spec>, would
//! drop lines of <protected_specs>", and for a record without the fields
//! today's line plus "(spec meaning not recorded)"; doctor's `seal_refused`
//! names `own_spec` when present.
//!
//! 227 (Djo): `writ seal --spec <id>` on a spec whose record exists but
//! cannot be read says "spec not found"; it returns the 218 message naming
//! the file and the error. The Python and MCP surfaces are tested in
//! crates/writ-py/tests/test_spec_unreadable_227.py and
//! crates/writ-mcp/tests/spec_unreadable_227.rs.
//!
//! Refusals are produced both ways: through the PostToolUse hook commands
//! `writ init -y` registers (as doctor_047.rs) and by a hand `writ seal`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

const ALPHA: &str = "alpha"; // the refused writer, spec "sa"
const BRAVO: &str = "bravo"; // whose sealed lines are protected, spec "sb"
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
            std::env::temp_dir().join(format!("writ-r226-{tag}-{}-{nanos}", std::process::id()));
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

/// Seal `PATH` by hand as `agent` on `spec`, with `extra` flags.
fn hand_seal(p: &Project, agent: &str, spec: &str, extra: &[&str]) -> Output {
    let mut args = vec![
        "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", PATH,
    ];
    args.extend_from_slice(extra);
    p.writ(Who::Agent(agent), &args)
}

/// The `seal_refused` events for `agent`.
fn events_of(p: &Project, agent: &str) -> Vec<Value> {
    p.refused_events()
        .into_iter()
        .filter(|e| e["agent_id"] == agent)
        .collect()
}

/// The receipt from the first seal (the baseline import) to now.
fn receipt(p: &Project) -> String {
    let first = p.seals().last().unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    text(&p.ok(
        Who::Agent("human"),
        &["handoff", "--since", &first, "--format", "receipt"],
    ))
}

/// The receipt's refusal lines for `agent`.
fn refusal_lines(r: &str, agent: &str) -> Vec<String> {
    r.lines()
        .skip_while(|l| !l.contains("Refusals in range"))
        .skip(1)
        .take_while(|l| l.trim_start().starts_with('-'))
        .filter(|l| l.contains(agent))
        .map(str::to_string)
        .collect()
}

/// bravo claims sb and seals "line 30 B"; alpha claims sa. Then alpha's
/// stale version (line 2 A, no line 30 B) is on disk.
fn foreign_shape(tag: &str) -> Project {
    let p = Project::new(tag);
    p.spec("sb", BRAVO);
    p.write(PATH, &numbered(40, &[(30, "B")]));
    assert!(
        hand_seal(&p, BRAVO, "sb", &[]).status.success(),
        "fixture: bravo seals"
    );
    p.spec("sa", ALPHA);
    p.write(PATH, &numbered(40, &[(2, "A")]));
    p
}

/// The 226 event contract for one foreign line refusal of alpha.
fn assert_foreign_event(e: &Value) {
    assert_eq!(
        e["own_spec"], "sa",
        "226: own_spec is the refuser's spec (alpha's sa): {e}"
    );
    assert_eq!(
        e["protected_specs"],
        json!(["sb"]),
        "226: protected_specs is the spec whose lines were kept (bravo's sb): {e}"
    );
    assert!(
        e.get("specs").is_some_and(|s| s.is_array()),
        "226: `specs` stays for old readers: {e}"
    );
}

// ── 226: the event carries both ids, each with one meaning ─────────────

#[test]
fn f226_hook_foreign_refusal_records_own_spec_and_protected_specs() {
    let p = foreign_shape("hook");
    let told = p.edit(ALPHA, "sess-a", "Write");
    assert_eq!(told.len(), 1, "fixture: alpha's hook seal is refused");
    let ev = events_of(&p, ALPHA);
    assert_eq!(ev.len(), 1, "fixture: one seal_refused event: {ev:?}");
    assert_foreign_event(&ev[0]);
}

#[test]
fn f226_hand_foreign_refusal_records_own_spec_and_protected_specs() {
    let p = foreign_shape("hand");
    let out = hand_seal(&p, ALPHA, "sa", &[]);
    assert!(!out.status.success(), "fixture: refused: {}", text(&out));
    let ev = events_of(&p, ALPHA);
    assert_eq!(ev.len(), 1, "fixture: one seal_refused event: {ev:?}");
    assert_foreign_event(&ev[0]);
}

#[test]
fn f226_receipt_says_on_own_spec_would_drop_lines_of_protected_specs() {
    let p = foreign_shape("receipt");
    assert_eq!(
        p.edit(ALPHA, "sess-a", "Write").len(),
        1,
        "fixture: hook refusal"
    );
    let r = receipt(&p);
    let lines = refusal_lines(&r, ALPHA);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("on sa, would drop lines of sb")),
        "226: the refusal line reads 'on sa, would drop lines of sb': {lines:?}\n{r}"
    );
}

/// The own line shape: alpha's own sealed line is gone because bravo's
/// version is on disk (bravo seals it with the foreign check switched off
/// for that one seal, the fixture switch of ruling 183).
#[test]
fn f226_own_line_refusal_lists_its_own_spec_as_protected() {
    let p = Project::new("own");
    p.spec("sa", ALPHA);
    p.spec("sb", BRAVO);
    p.write(PATH, &numbered(40, &[(2, "A")]));
    assert!(hand_seal(&p, ALPHA, "sa", &[]).status.success(), "fixture");
    std::thread::sleep(Duration::from_millis(1100));
    p.write(PATH, &numbered(40, &[(30, "B")]));
    let cfg = p.path(".writ/config.toml");
    let before = fs::read_to_string(&cfg).unwrap();
    fs::write(
        &cfg,
        format!("{before}\n[seal]\nforeign_line_check = false\n"),
    )
    .unwrap();
    let b = hand_seal(&p, BRAVO, "sb", &[]);
    fs::write(&cfg, before).unwrap();
    assert!(b.status.success(), "fixture: bravo seals: {}", text(&b));
    std::thread::sleep(Duration::from_millis(1100));
    p.write(PATH, &numbered(40, &[(10, "A2"), (30, "B")]));
    let out = hand_seal(&p, ALPHA, "sa", &[]);
    assert!(
        text(&out).contains("accept bravo's version"),
        "fixture: the own line refusal: {}",
        text(&out)
    );
    let ev = events_of(&p, ALPHA);
    assert_eq!(ev.len(), 1, "fixture: one event: {ev:?}");
    assert_eq!(ev[0]["own_spec"], "sa", "226: {}", ev[0]);
    assert_eq!(
        ev[0]["protected_specs"],
        json!(["sa"]),
        "226: an own line refusal protects its own spec: {}",
        ev[0]
    );
}

/// A record written before 0.4.7 (no own_spec, no protected_specs): the
/// receipt prints today's line and says the meaning was not recorded,
/// never a guessed "on ..., would drop lines of ...".
#[test]
fn f226_old_record_without_the_fields_says_spec_meaning_not_recorded() {
    let p = foreign_shape("old");
    assert_eq!(p.edit(ALPHA, "sess-a", "Write").len(), 1, "fixture");
    // An old record: the real one with the two fields removed (a record a
    // 0.4.6 binary wrote has the same shape).
    let log: String = p
        .read(".writ/security/events.jsonl")
        .lines()
        .map(|l| match serde_json::from_str::<Value>(l) {
            Ok(mut v) if v["event_type"] == "seal_refused" => {
                if let Some(m) = v.as_object_mut() {
                    m.remove("own_spec");
                    m.remove("protected_specs");
                }
                format!("{v}\n")
            }
            _ => format!("{l}\n"),
        })
        .collect();
    p.write(".writ/security/events.jsonl", &log);
    let r = receipt(&p);
    let lines = refusal_lines(&r, ALPHA);
    assert_eq!(lines.len(), 1, "fixture: the record is in range:\n{r}");
    assert!(
        lines[0].contains("specs ") && lines[0].contains("(spec meaning not recorded)"),
        "226: today's line plus '(spec meaning not recorded)': {}",
        lines[0]
    );
    assert!(
        !lines[0].contains("would drop lines of"),
        "226: an old record is not guessed: {}",
        lines[0]
    );
}

/// Guard (passes on 2556863): doctor's seal_refused already names the
/// refuser's own spec for a hand refusal (item 1 reads it from the seal
/// request, not from the event's `specs`), so doctor must keep it.
#[test]
fn g226_doctor_seal_refused_names_the_refusers_own_spec_for_a_hand_refusal() {
    let p = foreign_shape("doctor");
    let out = hand_seal(&p, ALPHA, "sa", &[]);
    assert!(!out.status.success(), "fixture: refused: {}", text(&out));
    let (v, _) = p.doctor_json();
    let f = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["check"] == "seal_refused")
        .unwrap_or_else(|| panic!("fixture: a seal_refused finding:\n{v:#}"));
    let msg = f["message"].as_str().unwrap_or_default();
    assert!(
        msg.contains("'alpha' (spec sa)") && !msg.contains("'alpha' (spec sb)"),
        "the message names alpha's own spec sa as alpha's: {msg}"
    );
}

/// Guard (passes on 2556863): the hook shape already names alpha's own spec.
#[test]
fn g226_doctor_seal_refused_names_the_refusers_own_spec_for_a_hook_refusal() {
    let p = foreign_shape("doctor-hook");
    assert_eq!(p.edit(ALPHA, "sess-a", "Write").len(), 1, "fixture");
    let (v, _) = p.doctor_json();
    let msg = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["check"] == "seal_refused")
        .and_then(|f| f["message"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(msg.contains("'alpha' (spec sa)"), "{msg}");
}

/// Guard (passes on 2556863): `specs` is still written and non-empty.
#[test]
fn g226_refusal_events_still_carry_specs() {
    let p = foreign_shape("specs");
    assert_eq!(p.edit(ALPHA, "sess-a", "Write").len(), 1, "fixture");
    let ev = events_of(&p, ALPHA);
    assert!(
        ev[0]["specs"].as_array().is_some_and(|s| !s.is_empty()),
        "{}",
        ev[0]
    );
}

// ── 227: an unreadable spec record is named, not "not found" ───────────

/// The 227 shape: alpha's spec record exists and is not JSON.
fn unreadable(tag: &str) -> Project {
    let p = Project::new(tag);
    p.spec("s", ALPHA);
    p.write(".writ/specs/s.json", "{not json\n");
    p.write(PATH, &numbered(40, &[(1, "x")]));
    p
}

#[test]
fn f227_cli_seal_names_the_unreadable_record_and_its_error() {
    let p = unreadable("cli");
    let before = p.seals().len();
    let out = hand_seal(&p, ALPHA, "s", &[]);
    let t = text(&out);
    assert!(!out.status.success(), "fixture: refused: {t}");
    assert!(
        !t.contains("spec not found"),
        "227: not 'spec not found' for a record that exists: {t}"
    );
    assert!(
        t.contains(".writ/specs/s.json") && t.contains("could not be read"),
        "227: the 218 message names the file and says it could not be read: {t}"
    );
    assert_eq!(p.seals().len(), before, "nothing was written");
}

/// Guard (passes on 2556863): a spec id with no record at all still says
/// the spec is not found.
#[test]
fn g227_cli_seal_on_a_missing_spec_still_says_not_found() {
    let p = Project::new("missing");
    p.write(PATH, &numbered(40, &[(1, "x")]));
    let out = hand_seal(&p, ALPHA, "nosuch", &[]);
    assert!(!out.status.success());
    assert!(text(&out).contains("not found"), "{}", text(&out));
}

/// Guard (item 7 ruling on 227): a command that does not seal names the
/// unreadable record neutrally, with the file and "could not be read", and
/// never says "seal refused" or "spec not found".
#[test]
fn g227_non_seal_commands_name_the_unreadable_record_without_seal_refused() {
    let p = unreadable("neutral");
    for args in [
        &["spec", "show", "s"][..],
        &["spec", "done", "s", "--agent", ALPHA, "--no-seal"][..],
    ] {
        let out = p.writ(Who::Agent(ALPHA), args);
        let t = text(&out);
        assert!(!out.status.success(), "writ {args:?} refuses: {t}");
        assert!(
            t.contains("the record of spec 's' could not be read")
                && t.contains(".writ/specs/s.json"),
            "227: writ {args:?} names the record and the file: {t}"
        );
        assert!(
            !t.contains("seal refused") && !t.contains("spec not found"),
            "227: writ {args:?} is not a seal and the record exists: {t}"
        );
    }
}
