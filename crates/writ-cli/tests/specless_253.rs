//! Finding 253 (0.4.7 plan item 17): a sealed change is never silent.
//! Assertions written before the code (retro rule 1); failing tests are
//! `#[ignore]`d with 253.
//!
//! The shape (Amis's four steps): a person in default settings (no
//! WRIT_AGENT_ID, no --agent, claims not strict) runs `writ seal -s "person
//! work"` with no spec. Today the seal warns, lands with no spec and exits
//! 0; then `writ status` shows nothing, `writ doctor` is clean, and `writ
//! finish` prints "Nothing to commit — no completed specs and no changes"
//! while git shows the change.
//!
//! Ruling (CC): the seal itself stays as it is. `writ status` counts the
//! file and names the seal as having no spec; `writ doctor` reports the
//! path as `left_out` with the reason "sealed with no spec", a fix a person
//! can paste that names the file, for a human or the sealer, and exits non
//! zero; `writ finish` (dry run and real) lists the path in its left out
//! list with the same reason and does not print "Nothing to commit" when
//! git sees a change. The fix is reporting, not committing: finish does
//! not commit the specless seal.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

const FILE: &str = "app.py";
const BASE: &str = "print('hi')\n";
const REASON: &str = "sealed with no spec";
const NOTHING: &str = "Nothing to commit";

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

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

impl Project {
    /// A git repository with app.py committed, `writ init -y --bare`, and
    /// init's own files committed through writ, so git and writ see no
    /// change.
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-s253-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join(FILE), BASE).unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok(None, &["init", "-y", "--bare"]);
        // init's own files (.gitignore, .writignore) go in through writ, so
        // both git and writ start with nothing pending.
        let s = Some("setup");
        p.ok(
            s,
            &[
                "spec", "add", "--id", "setup", "--title", "setup", "--claim",
            ],
        );
        p.ok(
            s,
            &[
                "seal",
                "-s",
                "init files",
                "--agent",
                "setup",
                "--spec",
                "setup",
            ],
        );
        p.ok(
            s,
            &["spec", "done", "setup", "--agent", "setup", "--no-seal"],
        );
        p.ok(None, &["finish", "-y"]);
        // writ never seals .writignore, so git lists it untracked after any
        // init; the user commits it here so git sees nothing (see the
        // report: that file alone would count as "git sees a change").
        p.git(&["add", ".writignore"]);
        p.git(&["commit", "-q", "--no-verify", "-m", "writignore"]);
        assert!(
            p.git(&["status", "--porcelain"]).trim().is_empty(),
            "fixture: git sees no change after setup"
        );
        p
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// `agent` None: a person at a shell in default settings.
    fn writ(&self, agent: Option<&str>, args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_writ"));
        c.args(args)
            .current_dir(&self.root)
            .env_remove("WRIT_AGENT_ID")
            .env_remove("WRIT_FORMAT")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("WRIT_AGENT_ID", a);
        }
        c.output().unwrap()
    }

    fn ok(&self, agent: Option<&str>, args: &[&str]) -> String {
        let out = self.writ(agent, args);
        assert!(out.status.success(), "writ {args:?}:\n{}", text(&out));
        text(&out)
    }

    /// Combined output of a person's command, whatever it exits with.
    fn ok_or_text(&self, args: &[&str]) -> String {
        text(&self.writ(None, args))
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim().to_string()
    }
}

/// Step 1: the person's seal with no spec. Returns the seal id.
fn specless(tag: &str) -> (Project, String) {
    let p = Project::new(tag);
    fs::write(p.root.join(FILE), format!("{BASE}print('person')\n")).unwrap();
    let out = p.writ(None, &["seal", "-s", "person work"]);
    let t = text(&out);
    assert!(out.status.success(), "fixture: the seal lands: {t}");
    assert!(t.contains("no spec"), "fixture: the seal warns: {t}");
    let log = p.writ(None, &["log", "--format", "json", "--limit", "1"]);
    let v: serde_json::Value = serde_json::from_slice(&log.stdout).unwrap();
    assert!(v[0]["spec_id"].is_null(), "fixture: no spec: {}", v[0]);
    assert!(
        p.git(&["status", "--porcelain"]).contains(FILE),
        "fixture: git sees the change"
    );
    (p, v[0]["id"].as_str().unwrap().to_string())
}

fn mentions_file_and_reason(out: &str) -> bool {
    out.lines().any(|l| l.contains(FILE) && l.contains(REASON))
        || out
            .split("\n\n")
            .any(|block| block.contains(FILE) && block.contains(REASON))
}

// ── Step 2: status ─────────────────────────────────────────────────────

#[test]
#[ignore = "finding 253: writ status does not count or name a seal with no spec (0.4.7 item 17, Amis)"]
fn f253_status_counts_the_file_and_names_the_seal_as_having_no_spec() {
    let (p, seal) = specless("status");
    let v: serde_json::Value =
        serde_json::from_slice(&p.writ(None, &["status", "--format", "json"]).stdout).unwrap();
    assert!(
        v["total_files_changed"].as_u64().unwrap_or(0) >= 1,
        "253: the sealed file counts in files changed: {v:#}"
    );
    let human = p.ok(None, &["status", "--format", "human"]);
    assert!(
        human.contains(&seal[..12]) && human.contains("no spec"),
        "253: status names seal {} as having no spec:\n{human}",
        &seal[..12]
    );
}

// ── Step 3: doctor ─────────────────────────────────────────────────────

#[test]
#[ignore = "finding 253: writ doctor is clean after a seal with no spec (0.4.7 item 17, Amis)"]
fn f253_doctor_reports_the_path_left_out_because_it_was_sealed_with_no_spec() {
    let (p, _) = specless("doctor");
    let out = p.writ(None, &["doctor", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("doctor json ({e}): {}", text(&out)));
    let f = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| {
            f["check"] == "left_out"
                && f["paths"]
                    .as_array()
                    .is_some_and(|ps| ps.iter().any(|x| x == FILE))
        })
        .unwrap_or_else(|| panic!("253: a left_out finding names {FILE}:\n{v:#}"));
    let msg = f["message"].as_str().unwrap_or_default();
    assert!(msg.contains(REASON), "253: the reason is {REASON:?}: {msg}");
    let fix = f["fix_command"].as_str().unwrap_or_default();
    assert!(
        fix.contains("writ") && fix.contains(FILE) && fix.contains("spec"),
        "253: a fix a person can paste that names {FILE}: {fix:?}"
    );
    assert_eq!(
        f["anyone_may_fix"], false,
        "253: the fix is for a human or the sealer: {f}"
    );
    assert_ne!(out.status.code(), Some(0), "253: doctor exits non zero");
    let human = p.ok_or_text(&["doctor"]);
    assert!(
        mentions_file_and_reason(&human),
        "253: doctor's text names {FILE} and {REASON:?}:\n{human}"
    );
}

// ── Step 4: finish ─────────────────────────────────────────────────────

#[test]
#[ignore = "finding 253: finish says 'Nothing to commit' while a seal with no spec is in git's changes (0.4.7 item 17, Amis)"]
fn f253_finish_lists_the_path_with_the_reason_and_does_not_say_nothing_to_commit() {
    let (p, _) = specless("finish");
    let head = p.head();
    for args in [&["finish", "--dry-run"][..], &["finish", "-y"][..]] {
        let out = p.ok_or_text(args);
        assert!(
            !out.contains(NOTHING),
            "253: {args:?} does not say {NOTHING:?} while git sees a change:\n{out}"
        );
        assert!(
            mentions_file_and_reason(&out),
            "253: {args:?} lists {FILE} as left out, {REASON:?}:\n{out}"
        );
    }
    // Reporting, not committing.
    assert_eq!(p.head(), head, "253: finish commits nothing");
    assert_eq!(
        p.git(&["show", &format!("HEAD:{FILE}")]),
        BASE,
        "253: the specless seal is not committed"
    );
}

/// Guard (passes on 51c7ece): with no change at all, finish still says
/// "Nothing to commit".
#[test]
fn g253_finish_with_no_change_still_says_nothing_to_commit() {
    let p = Project::new("nochange");
    assert!(
        p.git(&["status", "--porcelain"]).trim().is_empty(),
        "fixture: git sees no change"
    );
    let out = p.ok_or_text(&["finish", "--dry-run"]);
    assert!(out.contains(NOTHING), "{out}");
}

/// Guard (passes on 51c7ece): an agent's seal with a spec is unaffected:
/// no left_out for the file, and finish commits it.
#[test]
fn g253_an_agents_seal_with_a_spec_is_unaffected() {
    let p = Project::new("agent");
    let a = Some("alpha");
    p.ok(
        a,
        &["spec", "add", "--id", "s1", "--title", "s1", "--claim"],
    );
    fs::write(p.root.join(FILE), format!("{BASE}print('agent')\n")).unwrap();
    p.ok(
        a,
        &[
            "seal", "-s", "work", "--agent", "alpha", "--spec", "s1", "--paths", FILE,
        ],
    );
    p.ok(a, &["spec", "done", "s1", "--agent", "alpha", "--no-seal"]);
    let doc = p.ok_or_text(&["doctor"]);
    assert!(!doc.contains(REASON), "{doc}");
    let out = p.ok(None, &["finish", "-y"]);
    assert!(!out.contains(REASON), "{out}");
    assert!(
        p.git(&["show", &format!("HEAD:{FILE}")]).contains("agent"),
        "finish commits the agent's sealed work:\n{out}"
    );
}
