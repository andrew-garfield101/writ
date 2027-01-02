//! Sprint 12 item 2 slice 3: liveness from hooks.log (L1 to L5), the one
//! conflict class finish resolves (R1 to R6), and a worktree whose
//! directory and branch are both gone (W1' to W3'). Plan and assertion list:
//! TEAM_WRIT_DOCS/docs/sprints/sprint-12-inputs/haris-worktree-convergence-design.md
//! section 7.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

struct Project {
    dir: PathBuf,
    main: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(&self.dir);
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

fn lines(tag: &str) -> String {
    (1..=10).map(|i| format!("{tag} {i}\n")).collect()
}

impl Project {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("writ-wf3-{tag}-{}-{nanos}", std::process::id()));
        let main = dir.join("main");
        fs::create_dir_all(&main).unwrap();
        fs::create_dir_all(dir.join("home")).unwrap();
        let p = Self { dir, main };
        p.git(&p.main, &["init", "-q", "-b", "main"]);
        p.git(&p.main, &["config", "user.name", "t"]);
        p.git(&p.main, &["config", "user.email", "t@example.invalid"]);
        fs::write(p.main.join("a.txt"), lines("a")).unwrap();
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "-m", "base"]);
        p.ok(&p.main, "human", &["init", "-y", "--bare"]);
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "--no-verify", "-m", "init"]);
        p
    }

    fn env(&self, c: &mut Command) {
        c.env("HOME", self.dir.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .env_remove("WRIT_FORMAT")
            .env_remove("WRIT_DIR")
            .env_remove("WRIT_BIN")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
    }

    fn git(&self, cwd: &Path, args: &[&str]) {
        let mut c = Command::new("git");
        c.args(args).current_dir(cwd);
        self.env(&mut c);
        let out = c.output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    }

    fn writ(&self, cwd: &Path, agent: &str, args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_writ"));
        c.args(args).current_dir(cwd).env("WRIT_AGENT_ID", agent);
        self.env(&mut c);
        c.output().unwrap()
    }

    fn ok(&self, cwd: &Path, agent: &str, args: &[&str]) -> String {
        let out = self.writ(cwd, agent, args);
        assert!(out.status.success(), "writ {args:?}:\n{}", text(&out));
        text(&out)
    }

    /// Feed one hook payload to `writ hook` as Claude Code would, from `cwd`.
    fn hook(&self, cwd: &Path, event: &str, agent_id: Option<&str>) -> Output {
        let mut v = serde_json::json!({
            "session_id": "00000000-0000-4000-8000-0000000000aa",
            "hook_event_name": event,
            "cwd": cwd.display().to_string(),
            "tool_name": "Read",
            "tool_use_id": format!("toolu_{event}"),
            "tool_input": {"file_path": cwd.join("a.txt").display().to_string()},
        });
        if let Some(a) = agent_id {
            v["agent_id"] = serde_json::json!(a);
            v["agent_type"] = serde_json::json!("Explore");
        }
        let mut c = Command::new(env!("CARGO_BIN_EXE_writ"));
        c.arg("hook").current_dir(cwd);
        self.env(&mut c);
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(v.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// A sibling worktree `name` (branch `name`) whose done spec changes
    /// a.txt line `line` to `with`.
    fn worktree(&self, name: &str, line: usize, with: &str) -> PathBuf {
        let wt = self.dir.join(name);
        self.git(
            &self.main,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", name],
        );
        let spec = format!("s-{name}");
        self.ok(
            &wt,
            name,
            &["spec", "add", "--id", &spec, "--title", &spec, "--claim"],
        );
        let t = fs::read_to_string(wt.join("a.txt"))
            .unwrap()
            .replace(&format!("a {line}\n"), &format!("{with}\n"));
        fs::write(wt.join("a.txt"), t).unwrap();
        self.ok(
            &wt,
            name,
            &[
                "seal", "-s", "work", "--agent", name, "--spec", &spec, "--paths", "a.txt",
            ],
        );
        self.ok(
            &wt,
            name,
            &["spec", "done", &spec, "--agent", name, "-s", "done"],
        );
        wt
    }

    fn finish(&self) -> Output {
        self.writ(&self.main, "human", &["finish", "-y"])
    }

    fn head_a(&self) -> String {
        let out = Command::new("git")
            .args(["show", "HEAD:a.txt"])
            .current_dir(&self.main)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn log_records(&self) -> Vec<serde_json::Value> {
        fs::read_to_string(self.main.join(".writ/hooks.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}

/// L1, L2, L5: an agent with a tool record in the worktree and no
/// SubagentStop keeps the worktree out of finish with one line naming it;
/// after its SubagentStop the worktree folds. Records from the main
/// checkout carry no root.
#[test]
fn l1_l2_an_agent_running_in_the_worktree_keeps_it_out_until_it_stops() {
    let p = Project::new("l1");
    let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
    let o = p.hook(&wt, "PreToolUse", Some("agent0000000000a1"));
    assert!(o.status.success(), "{}", text(&o));
    let o = p.hook(&p.main, "PreToolUse", Some("agent0000000000m1"));
    assert!(o.status.success(), "{}", text(&o));
    let starts: Vec<_> = p
        .log_records()
        .into_iter()
        .filter(|r| r["outcome"] == "start")
        .collect();
    let wt_rec = starts
        .iter()
        .find(|r| r["agent_id"] == "agent0000000000a1")
        .expect("worktree start record");
    assert_eq!(
        Path::new(wt_rec["root"].as_str().expect("root on a worktree record"))
            .canonicalize()
            .unwrap(),
        wt.canonicalize().unwrap()
    );
    let main_rec = starts
        .iter()
        .find(|r| r["agent_id"] == "agent0000000000m1")
        .expect("main start record");
    assert!(main_rec.get("root").is_none(), "L5: {main_rec}");

    // L1
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains(
            "worktree wt-a (../wt-a) is live: agent Explore (agent0000000000a1) is still running; finish again after it stops"
        ),
        "{t}"
    );
    assert!(!p.head_a().contains("from wt-a"), "{t}");

    // L2
    let o = p.hook(&wt, "SubagentStop", Some("agent0000000000a1"));
    assert!(o.status.success(), "{}", text(&o));
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    assert!(p.head_a().contains("a 5 from wt-a\n"), "{t}");
}

/// L3: records older than the stale bound (30 min) say nothing; the
/// worktree folds.
#[test]
fn l3_records_past_the_stale_bound_do_not_hold_the_worktree() {
    let p = Project::new("l3");
    let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
    let old = (chrono::Utc::now() - chrono::Duration::minutes(31)).to_rfc3339();
    let rec = serde_json::json!({"event": "PostToolUse", "outcome": "start",
        "agent_id": "agent0000000000a1", "root": wt.display().to_string(), "ts": old});
    let log = p.main.join(".writ/hooks.log");
    let mut t = fs::read_to_string(&log).unwrap_or_default();
    t.push_str(&format!("{rec}\n"));
    fs::write(&log, t).unwrap();
    let out = p.finish();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(p.head_a().contains("a 5 from wt-a\n"));
}

/// L4: with no hook record for the worktree, the claim rule decides (an
/// open spec there claimed by a running holder keeps it out); once the log
/// shows the agent there stopped, the log decides and the worktree folds.
#[test]
fn l4_no_records_the_claim_rule_decides_then_the_log_does() {
    let p = Project::new("l4");
    let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
    // An open spec in the worktree, claimed by this test process (a
    // running holder: the claim records the writ process's parent).
    p.ok(
        &wt,
        "holder",
        &[
            "spec", "add", "--id", "open-x", "--title", "open", "--claim",
        ],
    );
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains("is live: spec 'open-x' is claimed by 'holder'"),
        "{t}"
    );
    p.hook(&wt, "PreToolUse", Some("agent0000000000a1"));
    p.hook(&wt, "SubagentStop", Some("agent0000000000a1"));
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    assert!(p.head_a().contains("a 5 from wt-a\n"), "{t}");
}

/// R fixture: a worktree inserts "wt ins" after a.txt line 5, then (in
/// seal order) main's done spec inserts "main ins" at the same point, or
/// the other way round with `main_first`.
fn both_inserted(p: &Project, main_first: bool) -> PathBuf {
    let wt = p.dir.join("wt-a");
    p.git(
        &p.main,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "wt-a"],
    );
    let seal_main = || {
        p.ok(
            &p.main,
            "mainer",
            &["spec", "add", "--id", "s-main", "--title", "m", "--claim"],
        );
        let t = fs::read_to_string(p.main.join("a.txt"))
            .unwrap()
            .replace("a 5\n", "a 5\nmain ins\n");
        fs::write(p.main.join("a.txt"), t).unwrap();
        p.ok(
            &p.main,
            "mainer",
            &[
                "seal", "-s", "m", "--agent", "mainer", "--spec", "s-main", "--paths", "a.txt",
            ],
        );
        p.ok(
            &p.main,
            "mainer",
            &["spec", "done", "s-main", "--agent", "mainer", "-s", "m"],
        );
    };
    let seal_wt = || {
        p.ok(
            &wt,
            "wter",
            &["spec", "add", "--id", "s-wt", "--title", "w", "--claim"],
        );
        let t = fs::read_to_string(wt.join("a.txt"))
            .unwrap()
            .replace("a 5\n", "a 5\nwt ins\n");
        fs::write(wt.join("a.txt"), t).unwrap();
        p.ok(
            &wt,
            "wter",
            &[
                "seal", "-s", "w", "--agent", "wter", "--spec", "s-wt", "--paths", "a.txt",
            ],
        );
        p.ok(
            &wt,
            "wter",
            &["spec", "done", "s-wt", "--agent", "wter", "-s", "w"],
        );
    };
    if main_first {
        seal_main();
        std::thread::sleep(std::time::Duration::from_millis(20));
        seal_wt();
    } else {
        seal_wt();
        std::thread::sleep(std::time::Duration::from_millis(20));
        seal_main();
    }
    wt
}

fn survival_green(p: &Project) {
    let s = p.writ(
        &p.main,
        "human",
        &["doctor", "--survival", "--format", "json"],
    );
    let v: serde_json::Value = serde_json::from_slice(&s.stdout).unwrap_or_default();
    let line = v["survival"].as_str().unwrap_or_default().to_string();
    assert!(
        s.status.success() && line.contains("survival green"),
        "{}",
        text(&s)
    );
}

fn converge_seal(p: &Project) -> serde_json::Value {
    let mut found: Vec<serde_json::Value> = fs::read_dir(p.main.join(".writ/seals"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter_map(|f| {
            let mut v: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&f).ok()?).ok()?;
            v.get("converged_from")?.as_object()?;
            v["__file"] = serde_json::json!(f.display().to_string());
            Some(v)
        })
        .collect();
    assert_eq!(found.len(), 1, "one converge seal");
    found.remove(0)
}

/// R1, R3, R4, R5: both inserted at the same point: the dry run and the
/// finish name the resolution, HEAD holds both in seal order, the commit
/// body names it, the converge seal records it signed, survival is green.
#[test]
fn r1_r5_both_inserted_lines_fold_with_a_note() {
    let p = Project::new("r1");
    both_inserted(&p, true);
    let note = "a.txt after line 5: both kept, main's lines first (main seal ";
    // R5
    let dry = p.writ(&p.main, "human", &["finish", "--dry-run"]);
    let t = text(&dry);
    assert_eq!(dry.status.code(), Some(0), "{t}");
    assert!(t.contains(note), "{t}");
    assert!(!p.head_a().contains("ins"), "dry run committed: {t}");
    // R1
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    assert!(t.contains(note) && t.contains(", wt-a seal "), "{t}");
    assert!(
        p.head_a().contains("a 5\nmain ins\nwt ins\na 6\n"),
        "{}",
        p.head_a()
    );
    // R3: the commit body.
    let body = Command::new("git")
        .args(["log", "-1", "--format=%B"])
        .current_dir(&p.main)
        .output()
        .unwrap();
    let body = String::from_utf8_lossy(&body.stdout).into_owned();
    assert!(
        body.contains("; resolved a.txt after line 5: both kept"),
        "{body}"
    );
    // The seal's signed record.
    let seal = converge_seal(&p);
    let r = &seal["converged_from"]["resolutions"][0];
    assert_eq!(r["path"], "a.txt", "{seal}");
    assert_eq!(r["after_line"], 5);
    assert_eq!(r["class"], "both-inserted");
    assert_eq!(r["left_first"], true);
    survival_green(&p);
    // R4: tamper with the resolution; verify fails on that seal.
    let id = seal["id"].as_str().unwrap().to_string();
    let file = seal["__file"].as_str().unwrap().to_string();
    let ok = p.writ(&p.main, "human", &["verify", "--seal", &id]);
    assert!(ok.status.success(), "{}", text(&ok));
    let mut raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    raw["converged_from"]["resolutions"][0]["after_line"] = serde_json::json!(6);
    fs::write(&file, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
    let bad = p.writ(&p.main, "human", &["verify", "--seal", &id]);
    assert!(
        !bad.status.success(),
        "tampered seal verified: {}",
        text(&bad)
    );
}

/// R1: the worktree's change sealed first: its lines go first.
#[test]
fn r1_the_older_seals_lines_go_first() {
    let p = Project::new("r1b");
    both_inserted(&p, false);
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    assert!(
        t.contains("a.txt after line 5: both kept, wt-a's lines first"),
        "{t}"
    );
    assert!(
        p.head_a().contains("a 5\nwt ins\nmain ins\na 6\n"),
        "{}",
        p.head_a()
    );
    survival_green(&p);
}

/// R2, R6: a replaced line, or resolve turned off, skips with the conflict line.
#[test]
fn r2_r6_replace_or_resolve_off_skips_with_the_conflict_line() {
    // R6
    let p = Project::new("r6");
    let cfg = p.main.join(".writ/config.toml");
    let mut c = fs::read_to_string(&cfg).unwrap();
    c.push_str("\n[worktree]\nresolve = false\n");
    fs::write(&cfg, c).unwrap();
    both_inserted(&p, true);
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains("worktree wt-a (../wt-a) not converged: changed in main"),
        "{t}"
    );
    assert!(!t.contains("both kept"), "{t}");
    assert!(!p.head_a().contains("wt ins"));
    // R2
    let p = Project::new("r2");
    let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
    let _ = wt;
    p.ok(
        &p.main,
        "mainer",
        &["spec", "add", "--id", "s-main", "--title", "m", "--claim"],
    );
    let t = fs::read_to_string(p.main.join("a.txt"))
        .unwrap()
        .replace("a 5\n", "a 5 from main\n");
    fs::write(p.main.join("a.txt"), t).unwrap();
    p.ok(
        &p.main,
        "mainer",
        &[
            "seal", "-s", "m", "--agent", "mainer", "--spec", "s-main", "--paths", "a.txt",
        ],
    );
    p.ok(
        &p.main,
        "mainer",
        &["spec", "done", "s-main", "--agent", "mainer", "-s", "m"],
    );
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains("not converged: changed in main") && t.contains("a.txt line 5"),
        "{t}"
    );
}

/// W fixture: worktree `wt-a` on branch `worktree-a` (Claude Code's name)
/// whose spec seals b.txt, commits it on the branch, then seals a change to
/// a.txt line 5 (so its last seal records the branch's own commit) and is
/// done. Then the worktree is removed and its branch deleted, as Claude
/// Code does when WorktreeCreate is not registered.
fn gone_worktree(p: &Project) {
    let wt = p.dir.join("wt-a");
    p.git(
        &p.main,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "worktree-a",
        ],
    );
    p.ok(
        &wt,
        "wter",
        &["spec", "add", "--id", "s-wt", "--title", "w", "--claim"],
    );
    fs::write(wt.join("b.txt"), "b from wt\n").unwrap();
    p.ok(
        &wt,
        "wter",
        &[
            "seal", "-s", "b", "--agent", "wter", "--spec", "s-wt", "--paths", "b.txt",
        ],
    );
    p.git(&wt, &["add", "b.txt"]);
    p.git(&wt, &["commit", "-q", "--no-verify", "-m", "b"]);
    let t = fs::read_to_string(wt.join("a.txt"))
        .unwrap()
        .replace("a 5\n", "a 5 from wt\n");
    fs::write(wt.join("a.txt"), t).unwrap();
    p.ok(
        &wt,
        "wter",
        &[
            "seal", "-s", "a", "--agent", "wter", "--spec", "s-wt", "--paths", "a.txt",
        ],
    );
    p.ok(
        &wt,
        "wter",
        &["spec", "done", "s-wt", "--agent", "wter", "-s", "w"],
    );
    p.git(
        &p.main,
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
    p.git(&p.main, &["branch", "-D", "worktree-a"]);
}

/// W1': directory and branch gone: doctor names the waiting spec, finish
/// lands the sealed lines from the store with the gone note, survival is
/// green, and doctor is quiet about it afterwards.
#[test]
fn w1_a_worktree_removed_with_its_branch_lands_from_the_store() {
    let p = Project::new("w1");
    gone_worktree(&p);
    let d = p.writ(&p.main, "human", &["doctor"]);
    let t = text(&d);
    assert!(
        t.contains("worktree wt-a (../wt-a) is gone; its sealed work (s-wt) folds from the store at the next finish"),
        "{t}"
    );
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    assert!(
        t.contains(
            "worktree wt-a (../wt-a): its path is gone; committed what it sealed (a.txt, b.txt)"
        ),
        "{t}"
    );
    assert!(p.head_a().contains("a 5 from wt\n"), "{t}");
    survival_green(&p);
    let d = p.writ(&p.main, "human", &["doctor"]);
    assert!(!text(&d).contains("wt-a"), "{}", text(&d));
}

/// W2': the same with the branch's commit pruned from git: the worktree
/// skips with the no base reason, finish exits 1, nothing crashes.
#[test]
fn w2_a_pruned_base_commit_skips_with_a_reason() {
    let p = Project::new("w2");
    gone_worktree(&p);
    p.git(&p.main, &["reflog", "expire", "--expire=now", "--all"]);
    p.git(&p.main, &["gc", "-q", "--prune=now"]);
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains("worktree wt-a (../wt-a) not converged: the commit its last seal recorded is no longer in git, so there is no base to merge from"),
        "{t}"
    );
    assert!(!t.contains("panicked") && !t.contains("Error:"), "{t}");
    assert!(!p.head_a().contains("from wt"));
}

/// W3': a worktree that converged, then was removed with its branch: finish
/// and doctor say nothing about it.
#[test]
fn w3_a_converged_worktree_removed_is_silent() {
    let p = Project::new("w3");
    let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
    let out = p.finish();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    p.git(
        &p.main,
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
    p.git(&p.main, &["branch", "-D", "wt-a"]);
    let out = p.writ(&p.main, "human", &["finish", "-y"]);
    let t = text(&out);
    assert!(!t.contains("wt-a"), "{t}");
    let d = p.writ(&p.main, "human", &["doctor"]);
    assert!(!text(&d).contains("wt-a"), "{}", text(&d));
}

/// Finding 326: after `git merge main` in a worktree, a file it brought in
/// that equals main's committed content is not an unsealed change: finish
/// folds the worktree, exit 0, with no unsealed line.
#[test]
fn f326_a_file_equal_to_mains_commit_is_not_unsealed() {
    let p = Project::new("f326");
    let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
    // Main commits a file by hand after the worktree forked.
    fs::write(p.main.join("tests.txt"), "test one\ntest two\n").unwrap();
    p.git(&p.main, &["add", "tests.txt"]);
    p.git(&p.main, &["commit", "-q", "--no-verify", "-m", "tests"]);
    // The worktree merges main: tests.txt arrives, git-clean, never sealed
    // in the worktree.
    p.git(&wt, &["add", "-A"]);
    p.git(&wt, &["commit", "-q", "--no-verify", "-m", "wt work"]);
    p.git(&wt, &["merge", "-q", "--no-edit", "main"]);
    assert_eq!(
        fs::read_to_string(wt.join("tests.txt")).unwrap(),
        "test one\ntest two\n"
    );
    let dry = p.writ(&p.main, "human", &["finish", "--dry-run"]);
    assert!(!text(&dry).contains("unsealed"), "{}", text(&dry));
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    assert!(!t.contains("unsealed"), "{t}");
    assert!(p.head_a().contains("a 5 from wt-a\n"), "{t}");
    // A file that differs from main's is still unsealed.
    let p = Project::new("f326b");
    let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
    fs::write(p.main.join("tests.txt"), "test one\n").unwrap();
    p.git(&p.main, &["add", "tests.txt"]);
    p.git(&p.main, &["commit", "-q", "--no-verify", "-m", "tests"]);
    fs::write(wt.join("tests.txt"), "test one\nlocal edit\n").unwrap();
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(t.contains("has unsealed changes: tests.txt"), "{t}");
}

/// Finding 325: the conflict line names a seal command that works: run in
/// the worktree after taking main's line, it lands the worktree at the
/// next finish (the worktree's spec is done, so a plain seal there would
/// belong to no spec).
#[test]
fn f325_the_named_seal_command_clears_the_conflict() {
    let p = Project::new("f325");
    let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
    p.ok(
        &p.main,
        "mainer",
        &["spec", "add", "--id", "s-main", "--title", "m", "--claim"],
    );
    let t = fs::read_to_string(p.main.join("a.txt"))
        .unwrap()
        .replace("a 5\n", "a 5 from main\n");
    fs::write(p.main.join("a.txt"), t).unwrap();
    p.ok(
        &p.main,
        "mainer",
        &[
            "seal", "-s", "m", "--agent", "mainer", "--spec", "s-main", "--paths", "a.txt",
        ],
    );
    p.ok(
        &p.main,
        "mainer",
        &["spec", "done", "s-main", "--agent", "mainer", "-s", "m"],
    );
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    let cmd = "writ seal --spec s-wt-a --paths a.txt";
    assert!(
        t.contains(&format!("seal it with `{cmd}`, then finish again")),
        "{t}"
    );
    // Take main's line 5 into the worktree's copy, keep the worktree's
    // change as a new line, and run the named command there.
    let merged = fs::read_to_string(wt.join("a.txt"))
        .unwrap()
        .replace("a 5 from wt-a\n", "a 5 from main\na 5 from wt-a\n");
    fs::write(wt.join("a.txt"), merged).unwrap();
    p.ok(
        &wt,
        "wt-a",
        &[
            "seal",
            "-s",
            "take main's line",
            "--spec",
            "s-wt-a",
            "--paths",
            "a.txt",
        ],
    );
    // The dry run and the finish print the same resolution line.
    let note = "a.txt line 5: wt-a's lines kept, they hold main's (main seal ";
    let dry = p.writ(&p.main, "human", &["finish", "--dry-run"]);
    assert!(text(&dry).contains(note), "{}", text(&dry));
    let out = p.finish();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    assert!(t.contains(note) && t.contains(", wt-a seal "), "{t}");
    let head = p.head_a();
    assert!(head.contains("a 5 from main\na 5 from wt-a\n"), "{head}");
    survival_green(&p);
}

/// Finding 325, the negative cases: main replaced line 5 with two lines and
/// the worktree's region lacks one of them, or holds them out of order:
/// the worktree still skips with the conflict line.
#[test]
fn f325_a_region_that_does_not_hold_mains_lines_in_order_still_skips() {
    for (tag, wt_lines) in [("missing", "m1\nw\n"), ("order", "m2\nm1\nw\n")] {
        let p = Project::new(&format!("f325{tag}"));
        let wt = p.worktree("wt-a", 5, "a 5 from wt-a");
        p.ok(
            &p.main,
            "mainer",
            &["spec", "add", "--id", "s-main", "--title", "m", "--claim"],
        );
        let t = fs::read_to_string(p.main.join("a.txt"))
            .unwrap()
            .replace("a 5\n", "m1\nm2\n");
        fs::write(p.main.join("a.txt"), t).unwrap();
        p.ok(
            &p.main,
            "mainer",
            &[
                "seal", "-s", "m", "--agent", "mainer", "--spec", "s-main", "--paths", "a.txt",
            ],
        );
        p.ok(
            &p.main,
            "mainer",
            &["spec", "done", "s-main", "--agent", "mainer", "-s", "m"],
        );
        let out = p.finish();
        assert_eq!(out.status.code(), Some(1), "{}", text(&out));
        let c = fs::read_to_string(wt.join("a.txt"))
            .unwrap()
            .replace("a 5 from wt-a\n", wt_lines);
        fs::write(wt.join("a.txt"), c).unwrap();
        p.ok(
            &wt,
            "wt-a",
            &["seal", "-s", "try", "--spec", "s-wt-a", "--paths", "a.txt"],
        );
        let out = p.finish();
        let t = text(&out);
        assert_eq!(out.status.code(), Some(1), "{tag}: {t}");
        assert!(
            t.contains("not converged: changed in main") && !t.contains("lines kept"),
            "{tag}: {t}"
        );
        assert!(!p.head_a().contains("\nw\n"), "{tag}");
    }
}
