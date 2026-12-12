//! Sprint 11 (0.4.7) item 2, findings 242 and 245. Assertions written before
//! the code (retro rule 1); failing tests are `#[ignore]`d with the finding
//! number until Amis lands item 2.
//!
//! 242 (ruling, sprint 10 log): `hook_killed` clears once its paths are
//! sealed by anyone (the killed hook's purpose was that seal); if the
//! killed hook's identity has no live session and the path is still
//! unsealed, the finding says a human may seal it, with a fix line a human
//! can paste. Exit: in the S3 killed-hook break, sealing models.py under a
//! fresh spec makes doctor exit 0 with no `hook_killed`.
//!
//! 245 (ruling): the stale claim message adds "(this host)" when the
//! recorded host is the local one.
//!
//! Fixture shapes: the 213 hooks.log shape of doctor_046.rs (a firing of a
//! dead pid that logged `start` and `attributed` and never `end`, then the
//! same pid's next firing starts and ends), on a path the killed hook's
//! identity sealed before under its own spec. "No live session" here means
//! the identity's spec is done and it holds no claim (the S3 break: the
//! first session finished and ended); "live" means it holds an open claim
//! taken from this test process, which is alive.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::Value;

const OWNER: &str = "web-builder";
const CAROL: &str = "carol";
const PATH: &str = "models.txt";
/// A pid no process holds (above every platform's pid_max).
const DEAD_PID: u32 = 4_000_001;

struct Project {
    root: PathBuf,
    bin: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(self.root.parent().unwrap());
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Who<'a> {
    Agent(&'a str),
    /// A person at a shell: no agent and no Claude Code variable.
    Person,
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

impl Project {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("writ-d047k-{tag}-{}-{nanos}", std::process::id()));
        let (root, bin) = (base.join("repo"), base.join("bin"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&bin).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_writ"), bin.join("writ")).unwrap();
        let p = Self { root, bin };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join(".gitignore"), ".writ/\n").unwrap();
        p.write("class User:\n    pass\n");
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok(Who::Agent("human"), &["init", "-y", "--bare"]);
        p
    }

    fn write(&self, content: &str) {
        fs::write(self.root.join(PATH), content).unwrap();
    }

    fn cmd(&self, program: &str, who: Who) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.root)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", self.bin.display()),
            )
            .env_remove("WRIT_AGENT_ID")
            .env_remove("WRIT_FORMAT")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
        if let Who::Agent(a) = who {
            c.env("WRIT_AGENT_ID", a);
        }
        c
    }

    fn git(&self, args: &[&str]) {
        let out = self.cmd("git", Who::Person).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    }

    fn writ(&self, who: Who, args: &[&str]) -> Output {
        self.cmd(self.bin.join("writ").to_str().unwrap(), who)
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, who: Who, args: &[&str]) -> String {
        let out = self.writ(who, args);
        assert!(
            out.status.success(),
            "writ {args:?} as {who:?}:\n{}",
            text(&out)
        );
        text(&out)
    }

    /// `agent` opens and claims `spec` and seals the path's current content.
    fn seal_under(&self, agent: &str, spec: &str) {
        let who = Who::Agent(agent);
        self.ok(
            who,
            &["spec", "add", "--id", spec, "--title", spec, "--claim"],
        );
        self.ok(
            who,
            &[
                "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", PATH,
            ],
        );
    }

    fn doctor(&self) -> (Value, Option<i32>) {
        let out = self.writ(Who::Person, &["doctor", "--format", "json"]);
        let v = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("doctor is not JSON ({e}):\n{}", text(&out)));
        (v, out.status.code())
    }

    fn doctor_text(&self) -> String {
        text(&self.writ(Who::Person, &["doctor"]))
    }

    fn append_log(&self, lines: &[String]) {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join(".writ").join("hooks.log"))
            .unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
    }

    fn spec_json(&self, id: &str) -> Value {
        serde_json::from_str(
            &fs::read_to_string(self.root.join(".writ/specs").join(format!("{id}.json"))).unwrap(),
        )
        .unwrap()
    }

    fn set_spec_json(&self, id: &str, v: &Value) {
        fs::write(
            self.root.join(".writ/specs").join(format!("{id}.json")),
            serde_json::to_string_pretty(v).unwrap(),
        )
        .unwrap();
    }
}

fn ts(ago_secs: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::seconds(ago_secs))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn findings<'a>(v: &'a Value, check: &str) -> Vec<&'a Value> {
    v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["check"] == check)
        .collect()
}

/// Whether the killed hook's identity still has a live session.
#[derive(Clone, Copy, PartialEq)]
enum Owner {
    /// Its spec is done and it holds no claim (the S3 break).
    Gone,
    /// It holds an open claim taken from this (live) test process.
    Live,
}

/// OWNER sealed the path under its spec; the path then changed on disk and
/// OWNER's PostToolUse hook for that edit was killed after `attributed`.
fn killed(tag: &str, owner: Owner) -> Project {
    let p = Project::new(tag);
    p.write("class User:\n    pass\n\nclass Order:\n    pass\n");
    p.seal_under(OWNER, "owner-task");
    match owner {
        Owner::Gone => {
            p.ok(
                Who::Agent(OWNER),
                &["spec", "done", "owner-task", "--agent", OWNER, "--no-seal"],
            );
        }
        Owner::Live => {}
    }
    std::thread::sleep(std::time::Duration::from_millis(1100));
    p.write("class User:\n    pass\n\nclass Order:\n    pass\n\nclass Note:\n    pass\n");
    p.append_log(&[
        format!(
            r#"{{"event":"PostToolUse","outcome":"start","session":"s-k","agent_id":"","agent_type":"","tool":"Write","tool_use_id":"t-k","ts":"{}","ms":0,"pid":{DEAD_PID}}}"#,
            ts(2)
        ),
        format!(
            r#"{{"event":"PostToolUse","outcome":"attributed","path":"{PATH}","agent":"{OWNER}","ts":"{}","ms":40,"pid":{DEAD_PID}}}"#,
            ts(2)
        ),
        format!(
            r#"{{"event":"Stop","outcome":"start","session":"s-k","agent_id":"","agent_type":"","tool":"","tool_use_id":"","ts":"{}","ms":0,"pid":{DEAD_PID}}}"#,
            ts(1)
        ),
        format!(
            r#"{{"event":"Stop","outcome":"end","ts":"{}","ms":5,"pid":{DEAD_PID}}}"#,
            ts(1)
        ),
    ]);
    let (v, _) = p.doctor();
    assert_eq!(
        findings(&v, "hook_killed").len(),
        1,
        "fixture: the 213 shape gives one hook_killed:\n{v:#}"
    );
    p
}

// ── 242 (i): a seal of the path by anyone clears it ────────────────────

#[test]
fn f242_hook_killed_clears_once_anyone_seals_the_path_under_a_fresh_spec() {
    // The S3 decision rule: the owner is gone; a person (carol here, as the
    // walker's follow up spec) seals the path; doctor exits 0.
    let p = killed("i-gone", Owner::Gone);
    p.seal_under(CAROL, "fresh");
    let (v, rc) = p.doctor();
    assert!(
        findings(&v, "hook_killed").is_empty(),
        "242: hook_killed clears once {PATH} is sealed by anyone:\n{v:#}"
    );
    assert_eq!(rc, Some(0), "242: doctor exits 0 after the seal:\n{v:#}");
    // The owner still live: the seal by another identity clears it too.
    let p = killed("i-live", Owner::Live);
    p.seal_under(CAROL, "fresh");
    let (v, _) = p.doctor();
    assert!(
        findings(&v, "hook_killed").is_empty(),
        "242: cleared by anyone's seal while the owner is live too:\n{v:#}"
    );
}

// ── 242 (ii): the identity is gone; a human may seal it ────────────────

#[test]
fn f242_identity_gone_path_unsealed_says_a_human_may_seal_with_a_pasteable_fix() {
    let p = killed("ii", Owner::Gone);
    let (v, _) = p.doctor();
    let k = findings(&v, "hook_killed");
    let f = k[0];
    let msg = f["message"].as_str().unwrap_or_default();
    assert!(
        msg.contains("a human may"),
        "242: the message says a human may seal it: {msg}"
    );
    let fix = f["fix_command"]
        .as_str()
        .unwrap_or_else(|| panic!("242: a fix is printed: {f}"));
    assert!(
        fix.contains("writ seal") && fix.contains(PATH),
        "242: {fix}"
    );
    assert!(
        !fix.contains(&format!("--agent {OWNER}")),
        "242: the fix is not for the gone identity only: {fix}"
    );
    assert_eq!(f["needs_human"], false, "{f}");
    assert_eq!(f["anyone_may_fix"], false, "a human, not any agent: {f}");
    let human = p.doctor_text();
    assert!(
        human.contains("a human may") && human.contains(fix),
        "242: text says so and prints the fix:\n{human}"
    );
    // A person pastes it: it seals the path and the finding clears.
    let out = p
        .cmd("sh", Who::Person)
        .arg("-c")
        .arg(fix)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "242: the fix runs as a person:\n{fix}\n{}",
        text(&out)
    );
    let (after, _) = p.doctor();
    assert!(
        findings(&after, "hook_killed").is_empty(),
        "242: pasting the fix clears it:\n{after:#}"
    );
}

// ── 242 (iii) guard: identity live, path unsealed: as today ────────────

#[test]
fn g242_identity_live_path_unsealed_keeps_the_finding_for_that_identity() {
    let p = killed("iii", Owner::Live);
    let (v, rc) = p.doctor();
    let k = findings(&v, "hook_killed");
    let f = k[0];
    assert_eq!(
        f["fix_command"],
        format!("writ seal --paths {PATH} --auto --agent {OWNER}"),
        "{f}"
    );
    assert_eq!(f["anyone_may_fix"], false, "{f}");
    assert!(
        f["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&format!("for '{OWNER}' only")),
        "{f}"
    );
    assert_eq!(rc, Some(1));
}

// ── 245: "(this host)" ─────────────────────────────────────────────────

fn local_host() -> String {
    let out = Command::new("hostname").output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The stale-claim break shape: a process named claude claims a spec and
/// exits, so the claim's pid is gone on this host.
fn ghost_claim(p: &Project, spec: &str) {
    p.ok(Who::Person, &["spec", "add", "--id", spec, "--title", spec]);
    #[cfg(unix)]
    std::os::unix::fs::symlink("/bin/sh", p.bin.join("claude")).unwrap();
    p.cmd(p.bin.join("claude").to_str().unwrap(), Who::Person)
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_SESSION_ID", "ghost-session")
        .args([
            "-c",
            &format!("writ spec claim {spec} --agent ghost > /dev/null 2>&1; :"),
        ])
        .output()
        .unwrap();
    assert_eq!(
        p.spec_json(spec)["claimed_host"].as_str(),
        Some(local_host().as_str()),
        "fixture: the claim records this host"
    );
}

#[test]
fn f245_stale_claim_on_this_host_says_this_host() {
    let p = Project::new("245");
    ghost_claim(&p, "tidy-readme");
    let (v, _) = p.doctor();
    let s = findings(&v, "stale_claim");
    assert_eq!(s.len(), 1, "fixture: one stale_claim:\n{v:#}");
    let msg = s[0]["message"].as_str().unwrap_or_default();
    assert!(msg.contains("has exited"), "fixture: the gone shape: {msg}");
    assert!(
        msg.contains("(this host)"),
        "245: the local host is named as this host: {msg}"
    );
    assert!(p.doctor_text().contains("(this host)"), "245: text too");
}

/// Guard: a claim recorded on another host never says "(this host)".
#[test]
fn g245_stale_claim_on_another_host_does_not_say_this_host() {
    let p = Project::new("245-other");
    ghost_claim(&p, "far-task");
    let mut rec = p.spec_json("far-task");
    rec["claimed_host"] = Value::from("other-host.invalid");
    let old = (chrono::Utc::now() - chrono::Duration::hours(3)).to_rfc3339();
    for k in ["last_activity", "updated_at", "claimed_at"] {
        if rec.get(k).is_some() {
            rec[k] = Value::from(old.clone());
        }
    }
    p.set_spec_json("far-task", &rec);
    let (v, _) = p.doctor();
    let s = findings(&v, "stale_claim");
    assert_eq!(s.len(), 1, "fixture: the idle foreign-host claim:\n{v:#}");
    let msg = s[0]["message"].as_str().unwrap_or_default();
    assert!(msg.contains("other-host.invalid"), "fixture: {msg}");
    assert!(
        !msg.contains("(this host)"),
        "245: another host is not this host: {msg}"
    );
}

// ── 251: hook_killed suppresses left_out for its paths ─────────────────

/// Finding 251 (ruling, sprint 11 plan): while a `hook_killed` finding
/// stands for a path, doctor does not also report that path as `left_out`
/// (whose fix any agent may run), the same way `seal_refused` does: one
/// finding per path. Both shapes: the killed hook's identity gone (the S3
/// break) and live.
#[test]
#[ignore = "finding 251: hook_killed and left_out both name the path (0.4.7, Amis)"]
fn f251_a_path_named_by_hook_killed_has_no_left_out_finding() {
    for (tag, owner) in [("251-gone", Owner::Gone), ("251-live", Owner::Live)] {
        let p = killed(tag, owner);
        let (v, _) = p.doctor();
        let k = findings(&v, "hook_killed");
        assert!(
            k.iter().any(|f| f["paths"]
                .as_array()
                .is_some_and(|ps| ps.iter().any(|x| x == PATH))),
            "fixture ({tag}): hook_killed names {PATH}:\n{v:#}"
        );
        let both: Vec<&str> = v["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| {
                f["paths"]
                    .as_array()
                    .is_some_and(|ps| ps.iter().any(|x| x == PATH))
            })
            .filter_map(|f| f["check"].as_str())
            .collect();
        assert!(
            findings(&v, "left_out").iter().all(|f| !f["paths"]
                .as_array()
                .is_some_and(|ps| ps.iter().any(|x| x == PATH))),
            "251 ({tag}): no left_out for {PATH} while hook_killed stands; checks naming it: {both:?}"
        );
        assert_eq!(both, ["hook_killed"], "251 ({tag}): one finding per path");
    }
}
