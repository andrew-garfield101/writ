//! Finding 260 (Haris, 0.4.7 item 11): the incremental survival run said "none lost" when
//! lines were lost. A committed spec not sealed since the last green run was never audited
//! again when HEAD moved (a hand commit, a pull, a merge). Haris's I4 at this repository's
//! size: 300 lines cut from repo.rs by `git commit --no-verify`; the incremental run said
//! green, 0 lost; the full run said 10 lost, 7 red findings.
//!
//! Design (evidence/0.4.7-survival/design.md, with CC's adjustments of 2026-12-13): an
//! anchor in `.writ/survival_anchor.json` (its own file, never read by the fast tier),
//! written only by a run that is green with no notes. An incremental run audits in full the
//! open specs, the specs of seals the anchor lacks, newly committed or noted specs, and the
//! committed specs on paths whose HEAD blob changed and lost a line the verdict relied on.
//! A full run is forced when there is no anchor, the writ version differs, the ignore files
//! or the accepted removals changed, a seal the anchor saw is gone (gc), a spec it saw
//! committed is uncommitted again, or there is no git HEAD.
//!
//! Assertions written before the code (retro rule 1); failing tests are `#[ignore]`d with
//! 260. The doctor output says nothing today about which kind of survival run it made, so
//! these tests name the field the output needs (Bri's proposal, for CC and Haris):
//! `survival_run: {"kind": "full" | "incremental" | "cached", "reason": "<why full>"}` in
//! `writ doctor --survival --format json`.
//!
//! Not covered: a seal whose timestamp is before the anchor's newest (clock skew; a seal's
//! timestamp cannot be set from outside without breaking its signature). The anchor's
//! format is Haris's; only its file name and when it exists are asserted.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::Value;

const CACHE: &str = ".writ/survival_cache.json";
const ANCHOR: &str = ".writ/survival_anchor.json";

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

fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

impl Project {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-s260-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        p.write("f.txt", &lines(40));
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "fixture"]);
        p.ok("human", &["init", "-y", "--bare"]);
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "--no-verify", "-m", "writ init"]);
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

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    }

    fn writ(&self, agent: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_writ"))
            .args(args)
            .current_dir(&self.root)
            .env("WRIT_AGENT_ID", agent)
            .env_remove("WRIT_FORMAT")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, agent: &str, args: &[&str]) -> String {
        let out = self.writ(agent, args);
        assert!(
            out.status.success(),
            "writ {args:?} as {agent}:\n{}",
            text(&out)
        );
        text(&out)
    }

    /// `agent` opens and claims `spec` (once) and seals `rel` as it is on disk.
    fn seal(&self, agent: &str, spec: &str, rel: &str, extra: &[&str]) {
        if !self.path(&format!(".writ/specs/{spec}.json")).exists() {
            self.ok(
                agent,
                &["spec", "add", "--id", spec, "--title", spec, "--claim"],
            );
        }
        let mut args = vec![
            "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", rel,
        ];
        args.extend_from_slice(extra);
        self.ok(agent, &args);
    }

    /// `writ doctor --survival --format json`, as a person.
    fn survival(&self) -> Value {
        let out = self.writ("human", &["doctor", "--survival", "--format", "json"]);
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("doctor --survival is not JSON ({e}):\n{}", text(&out)))
    }

    /// The full run: cache and anchor removed first.
    fn survival_full(&self) -> Value {
        let _ = fs::remove_file(self.path(CACHE));
        let _ = fs::remove_file(self.path(ANCHOR));
        self.survival()
    }

    fn pause(&self) {
        // Seals, commits and the cache key are timestamped; keep each step distinct.
        std::thread::sleep(Duration::from_millis(1100));
    }
}

/// The survival verdict: lost count, green, and the survival findings.
#[derive(Debug, PartialEq)]
struct Verdict {
    lost: usize,
    green: bool,
    findings: Vec<(String, String, String)>,
}

fn verdict(v: &Value) -> Verdict {
    let s = v["survival"].as_str().unwrap_or_default();
    let lost = s
        .split("survival red: ")
        .nth(1)
        .and_then(|r| r.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let mut findings: Vec<(String, String, String)> = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["check"] == "survival")
        .map(|f| {
            (
                f["check"].as_str().unwrap_or_default().to_string(),
                f["severity"].as_str().unwrap_or_default().to_string(),
                f["message"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    findings.sort();
    Verdict {
        lost,
        green: s.contains("survival green"),
        findings,
    }
}

fn run_kind(v: &Value) -> (String, String) {
    (
        v["survival_run"]["kind"]
            .as_str()
            .unwrap_or("<no survival_run.kind in doctor --survival --format json>")
            .to_string(),
        v["survival_run"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// Haris's G2 fixture, small: alpha's spec `sa` adds a line to f.txt and is finished
/// (committed); bob's spec `mid` is open with one seal; then a green survival run.
fn committed_and_open(tag: &str) -> Project {
    let p = Project::new(tag);
    p.write(
        "f.txt",
        &lines(40).replace("line 20\n", "line 20\nalpha owns this line\n"),
    );
    p.seal("alpha", "sa", "f.txt", &[]);
    p.ok(
        "alpha",
        &["spec", "done", "sa", "--agent", "alpha", "-s", "done"],
    );
    p.ok("human", &["finish", "-y"]);
    p.pause();
    p.write("mid.txt", "bob\n");
    p.seal("bob", "mid", "mid.txt", &[]);
    let first = p.survival();
    assert!(
        verdict(&first).green,
        "fixture: the first run is green: {}",
        first["survival"]
    );
    p.pause();
    p
}

/// A hand commit (`--no-verify`) that drops alpha's committed line.
fn drop_committed_line(p: &Project) {
    p.write(
        "f.txt",
        &p.read("f.txt").replace("alpha owns this line\n", ""),
    );
    p.git(&[
        "commit",
        "-q",
        "-am",
        "drop a line outside writ",
        "--no-verify",
    ]);
}

// ── (a) the I4 shape: the headline test ────────────────────────────────

#[test]
fn f260_a_hand_commit_dropping_sealed_lines_reads_red_on_the_incremental_run() {
    let p = committed_and_open("i4");
    drop_committed_line(&p);
    p.write("later.txt", "carol\n");
    p.seal("carol", "later", "later.txt", &[]);
    let warm = verdict(&p.survival());
    let cold = verdict(&p.survival_full());
    assert!(
        cold.lost >= 1 && !cold.green,
        "fixture: the full run is red: {cold:?}"
    );
    assert_eq!(
        warm, cold,
        "260: the incremental run reports the same lost count and findings as the full run"
    );
}

#[test]
fn f260_a_hand_commit_dropping_sealed_lines_with_no_new_seal_reads_red_too() {
    let p = committed_and_open("i4-head-only");
    drop_committed_line(&p);
    let warm = verdict(&p.survival());
    let cold = verdict(&p.survival_full());
    assert!(cold.lost >= 1, "fixture: the full run is red: {cold:?}");
    assert_eq!(warm, cold, "260: HEAD moved with no seal; same verdict");
}

// ── (b) I1 to I3: incremental equals full (guards, hold today) ─────────

#[test]
fn g260_i1_one_seal_of_a_small_file_incremental_equals_full() {
    let p = committed_and_open("i1");
    p.write("small.txt", "one\n");
    p.seal("bob", "mid", "small.txt", &[]);
    let warm = verdict(&p.survival());
    assert_eq!(warm, verdict(&p.survival_full()), "I1");
    assert!(warm.green, "{warm:?}");
}

#[test]
fn g260_i2_one_seal_of_a_large_file_incremental_equals_full() {
    let p = committed_and_open("i2");
    p.write("large.txt", &lines(5000));
    p.seal("bob", "mid", "large.txt", &[]);
    let warm = verdict(&p.survival());
    assert_eq!(warm, verdict(&p.survival_full()), "I2");
    assert!(warm.green, "{warm:?}");
}

#[test]
fn g260_i3_head_moved_by_one_added_line_incremental_equals_full() {
    let p = committed_and_open("i3");
    p.write("f.txt", &format!("{}line 41\n", p.read("f.txt")));
    p.git(&["commit", "-q", "-am", "one line by hand", "--no-verify"]);
    let warm = verdict(&p.survival());
    assert_eq!(warm, verdict(&p.survival_full()), "I3");
    assert!(warm.green, "{warm:?}");
}

// ── (c) the run kind, and every condition that forces a full run ───────

#[test]
fn f260_the_run_kind_is_reported_cached_incremental_and_full() {
    let p = committed_and_open("kinds");
    let (kind, _) = run_kind(&p.survival());
    assert_eq!(kind, "cached", "260: nothing changed since the green run");
    p.write("small.txt", "one\n");
    p.seal("bob", "mid", "small.txt", &[]);
    let (kind, _) = run_kind(&p.survival());
    assert_eq!(kind, "incremental", "260: one new seal");
    let (kind, reason) = run_kind(&p.survival_full());
    assert_eq!(kind, "full", "260: no cache and no anchor");
    assert!(!reason.is_empty(), "260: a full run says why");
}

/// After the fixture's green run, `change` makes the state one the anchor cannot vouch
/// for; the next run must be a full one, with a reason.
fn assert_forces_full(tag: &str, what: &str, change: impl Fn(&Project)) {
    let p = committed_and_open(tag);
    change(&p);
    let v = p.survival();
    let (kind, reason) = run_kind(&v);
    assert_eq!(
        kind, "full",
        "260: {what} forces a full run: {}",
        v["survival"]
    );
    assert!(!reason.is_empty(), "260: the full run says why ({what})");
}

#[test]
fn f260_full_run_forced_when_the_anchor_is_from_another_writ_version() {
    assert_forces_full("version", "an anchor from another writ version", |p| {
        for f in [CACHE, ANCHOR] {
            if let Ok(t) = fs::read_to_string(p.path(f)) {
                if let Ok(mut v) = serde_json::from_str::<Value>(&t) {
                    if v.get("version").is_some() {
                        v["version"] = Value::from("0.0.1");
                        fs::write(p.path(f), v.to_string()).unwrap();
                    }
                }
            }
        }
    });
}

#[test]
fn f260_full_run_forced_when_the_ignore_files_change() {
    assert_forces_full("ignore", "a changed .writignore", |p| {
        let w = p.read(".writignore");
        p.write(".writignore", &format!("{w}*.tmp\n"));
    });
}

#[test]
fn f260_full_run_forced_when_accepted_removals_change() {
    assert_forces_full("removals", "finish --accept-removals", |p| {
        // carol drops bob's sealed line on purpose (a seal that captured another spec's
        // removal); only `finish --accept-removals <seal>` changes the accepted removals
        // (.writ/survival_accepted.json), which is what the anchor keys on.
        p.write("mid.txt", "carol\n");
        p.seal("carol", "cut", "mid.txt", &["--allow-removals", "mid.txt"]);
        let log = p.writ("human", &["log", "--format", "json", "--limit", "1"]);
        let newest: Value = serde_json::from_slice(&log.stdout).unwrap();
        let id = newest[0]["id"].as_str().unwrap().to_string();
        p.ok("human", &["finish", "-y", "--accept-removals", &id]);
        assert!(
            p.path(".writ/survival_accepted.json").exists(),
            "fixture: finish --accept-removals wrote .writ/survival_accepted.json"
        );
    });
}

/// `gc run --committed` on the fixture: removes alpha's committed seal and records it in
/// `.writ/gc-log.jsonl`.
fn gc_committed(p: &Project) {
    let before = fs::read_dir(p.path(".writ/seals")).unwrap().count();
    p.ok(
        "human",
        &["gc", "run", "--committed", "--keep-days", "0", "--yes"],
    );
    let after = fs::read_dir(p.path(".writ/seals")).unwrap().count();
    assert!(
        after < before,
        "fixture: gc removed a seal ({before} to {after})"
    );
    assert!(
        p.read(".writ/gc-log.jsonl").contains("\"id\""),
        "fixture: gc recorded what it removed"
    );
}

fn anchor_key(p: &Project) -> String {
    serde_json::from_str::<Value>(&p.read(CACHE)).unwrap_or_default()["anchor_key"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn info(v: &Value) -> String {
    v["survival_info"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

// Ruling on 261 and 262 (replaces f260_full_run_forced_when_a_seal_the_anchor_saw_is_gcd):
// a seal gc archived is known, so the anchor still vouches for the rest.
#[test]
fn f262_a_seal_gc_archived_is_known_the_run_stays_incremental_and_writes_the_anchor() {
    let p = committed_and_open("gc-known");
    let before = anchor_key(&p);
    assert!(!before.is_empty(), "fixture: the green run wrote an anchor");
    gc_committed(&p);
    let v = p.survival();
    let (kind, reason) = run_kind(&v);
    assert_eq!(
        kind, "incremental",
        "262: a gc archived seal is known ({reason})"
    );
    assert!(verdict(&v).green, "262: {}", v["survival"]);
    assert!(
        info(&v).contains("gc-log.jsonl"),
        "262: the removed seals are a note: {}",
        info(&v)
    );
    let after = anchor_key(&p);
    assert!(
        !after.is_empty() && after != before,
        "262: the run wrote a new anchor (before {before}, after {after})"
    );
    p.pause();
    p.write("small.txt", "one\n");
    p.seal("bob", "mid", "small.txt", &[]);
    let (kind, reason) = run_kind(&p.survival());
    assert_eq!(kind, "incremental", "262: and the next run too ({reason})");
}

#[test]
fn f262_a_seal_gone_with_no_gc_record_forces_a_full_run_with_a_note_and_no_anchor() {
    let p = committed_and_open("gc-unexplained");
    let anchor = serde_json::from_str::<Value>(&p.read(ANCHOR)).unwrap();
    let alpha: Vec<String> = serde_json::from_str::<Value>(&p.read(".writ/specs/sa.json")).unwrap()
        ["sealed_by"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    let gone = alpha
        .iter()
        .find(|id| anchor["seals"].as_array().unwrap().iter().any(|s| s == *id))
        .expect("fixture: the anchor saw alpha's seal");
    fs::remove_file(p.path(&format!(".writ/seals/{gone}.json"))).unwrap();
    let v = p.survival();
    let (kind, reason) = run_kind(&v);
    assert_eq!(
        kind, "full",
        "262: an unexplained missing seal voids the anchor"
    );
    assert!(
        reason.contains("no removal"),
        "262: the reason says gc recorded no removal: {reason}"
    );
    assert!(
        info(&v).contains("gc recorded no removal"),
        "262: a note names it: {}",
        info(&v)
    );
    assert!(
        anchor_key(&p).is_empty(),
        "262: a run that did not check everything leaves no anchor"
    );
}

/// Finding 262: `writ log --all` lists what remains after `gc run --committed`.
#[test]
fn f262_log_all_after_gc_of_a_committed_seal_does_not_fail() {
    let p = committed_and_open("log-all");
    gc_committed(&p);
    let out = p.writ("human", &["log", "--all", "--format", "json"]);
    assert!(
        out.status.success(),
        "262: writ log --all after gc: {}",
        text(&out)
    );
    assert!(
        text(&out).contains("mid"),
        "262: bob's open seal is still listed: {}",
        text(&out)
    );
}

// ── 262 gaps (Bri, assert-262-gaps): the anchor after a gc still catches a drop, and a
// mixed gc leaves no anchor ─────────────────────────────────────────────────────────────

/// `agent` seals one new line into `rel` under `spec`, marks it done, and finishes: a
/// committed spec. Returns the line.
fn commit_a_line(p: &Project, agent: &str, spec: &str, rel: &str) -> String {
    let line = format!("{agent} owns this line\n");
    // Mid-file, in a file writ's baseline has (a file first seen by a seal as added is
    // another shape; see the note on the gap tests).
    p.write(
        rel,
        &p.read(rel)
            .replacen("line 30\n", &format!("line 30\n{line}"), 1),
    );
    p.seal(agent, spec, rel, &[]);
    p.ok(
        agent,
        &["spec", "done", spec, "--agent", agent, "-s", "done"],
    );
    p.ok("human", &["finish", "-y"]);
    line
}

/// A hand commit (`--no-verify`) that drops `line` from `rel`.
fn drop_line_by_hand(p: &Project, rel: &str, line: &str) {
    p.write(rel, &p.read(rel).replace(line, ""));
    p.git(&[
        "commit",
        "-q",
        "-am",
        "drop a line outside writ",
        "--no-verify",
    ]);
}

/// Guard (passes on 3de6510 plus Haris's 262 core): after a gc archived seal, a hand
/// commit that drops sealed lines of a committed spec whose seals are still in the store
/// reads red on the incremental run, the same verdict as the full run. Two orders: (a) the
/// anchor in effect predates the gc; (b) the gc-known run rewrote the anchor and a later
/// green run vouched for carol's committed spec before the drop.
#[test]
fn g262_after_a_gc_a_hand_commit_dropping_a_live_committed_specs_line_reads_red() {
    // (a) anchor from before the gc; carol commits after it; the drop; one run.
    let p = committed_and_open("gc-then-drop-a");
    gc_committed(&p);
    p.pause();
    let line = commit_a_line(&p, "carol", "sc", "f.txt");
    p.pause();
    drop_line_by_hand(&p, "f.txt", &line);
    let warm = p.survival();
    let (kind, reason) = run_kind(&warm);
    let warm = verdict(&warm);
    let cold = verdict(&p.survival_full());
    assert!(
        cold.lost >= 1 && !cold.green,
        "fixture (a): the full run is red: {cold:?}"
    );
    assert_eq!(
        warm, cold,
        "262 (a): after a gc archived seal, the {kind} run ({reason}) reads the drop as the full run does"
    );

    // (b) the gc-known run writes the anchor; carol commits; a green run vouches for her
    // spec; then the drop.
    let p = committed_and_open("gc-then-drop-b");
    p.pause();
    gc_committed(&p);
    let v = p.survival();
    assert!(
        verdict(&v).green,
        "fixture (b): green after the gc: {}",
        v["survival"]
    );
    p.pause();
    let line = commit_a_line(&p, "carol", "sc", "f.txt");
    let v = p.survival();
    assert!(
        verdict(&v).green,
        "fixture (b): green with carol committed: {}",
        v["survival"]
    );
    assert!(
        !anchor_key(&p).is_empty(),
        "fixture (b): that run wrote an anchor"
    );
    p.pause();
    drop_line_by_hand(&p, "f.txt", &line);
    let warm = p.survival();
    let (kind, reason) = run_kind(&warm);
    let warm = verdict(&warm);
    let cold = verdict(&p.survival_full());
    assert!(
        cold.lost >= 1 && !cold.green,
        "fixture (b): the full run is red: {cold:?}"
    );
    assert_eq!(
        warm, cold,
        "262 (b): with the anchor written after a gc, the {kind} run ({reason}) reads the drop as the full run does"
    );
}

/// Finding 271 (0.4.7 item 21, ruling CC 2026-12-23): alpha's committed spec has all its
/// seals gc archived; a hand commit then drops alpha's sealed line. The incremental run
/// audits alpha's spec again against the anchor's saved lines: red, and the loss names the
/// gc'd seal from gc-log.jsonl. The full run has no anchor and cannot check alpha's lines:
/// not red, and the verdict carries the note "N specs' seals are gc archived; their lines
/// were not checked", never a silent green.
#[test]
fn f262_after_a_gc_archived_seal_a_hand_commit_dropping_sealed_lines_still_reads_red() {
    let p = committed_and_open("gc-271");
    let alpha: Vec<String> = serde_json::from_str::<Value>(&p.read(".writ/specs/sa.json")).unwrap()
        ["sealed_by"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    gc_committed(&p);
    for id in &alpha {
        assert!(
            !p.path(&format!(".writ/seals/{id}.json")).exists()
                && p.read(".writ/gc-log.jsonl").contains(id.as_str()),
            "fixture: alpha's seal {id} is gc archived and recorded"
        );
    }
    p.pause();
    drop_committed_line(&p);

    // Incremental: the anchor from the fixture's green run is in effect.
    let warm = p.survival();
    let (kind, reason) = run_kind(&warm);
    let w = verdict(&warm);
    assert!(
        w.lost >= 1 && !w.green,
        "271: the {kind} run ({reason}) reads alpha's dropped line as lost: {}",
        warm["survival"]
    );
    let said = format!("{}\n{:?}\n{}", warm["survival"], w.findings, info(&warm));
    assert!(
        alpha.iter().any(|id| said.contains(&id[..12])),
        "271: the loss names alpha's gc'd seal ({:?}):\n{said}",
        alpha.iter().map(|id| &id[..12]).collect::<Vec<_>>()
    );

    // Full: no anchor, alpha's lines cannot be checked; a note, not a silent green.
    let cold = p.survival_full();
    let c = verdict(&cold);
    assert_eq!(
        c.lost, 0,
        "271: the full run does not invent a loss: {}",
        cold["survival"]
    );
    assert!(
        info(&cold).contains("1 specs' seals are gc archived; their lines were not checked"),
        "271: the full run says alpha's lines were not checked: {}",
        info(&cold)
    );
}

/// Two seals the anchor saw are gone: gc recorded one in `.writ/gc-log.jsonl`, the other
/// has no record. One unexplained seal is enough: a full run, a note, and no anchor.
#[test]
fn f262_one_seal_gc_recorded_and_one_unrecorded_forces_a_full_run_and_no_anchor() {
    let p = committed_and_open("gc-mixed");
    p.pause();
    commit_a_line(&p, "dave", "sd", "f.txt");
    let v = p.survival();
    assert!(
        verdict(&v).green,
        "fixture: green with dave committed: {}",
        v["survival"]
    );
    let anchor = serde_json::from_str::<Value>(&p.read(ANCHOR)).unwrap();
    let seen = |spec: &str| -> String {
        let ids: Vec<String> =
            serde_json::from_str::<Value>(&p.read(&format!(".writ/specs/{spec}.json"))).unwrap()
                ["sealed_by"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect();
        ids.into_iter()
            .find(|id| anchor["seals"].as_array().unwrap().iter().any(|s| s == id))
            .unwrap_or_else(|| panic!("fixture: the anchor saw a seal of {spec}"))
    };
    let (alpha, dave) = (seen("sa"), seen("sd"));
    p.pause();
    gc_committed(&p);
    for id in [&alpha, &dave] {
        assert!(
            !p.path(&format!(".writ/seals/{id}.json")).exists(),
            "fixture: gc removed {id}"
        );
    }
    // dave's removal loses its record; alpha's stays.
    let log = p.read(".writ/gc-log.jsonl");
    let kept: String = log
        .lines()
        .filter(|l| !l.contains(dave.as_str()))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(
        kept.contains(alpha.as_str()) && !kept.contains(dave.as_str()),
        "fixture: gc-log.jsonl keeps alpha's record only:\n{log}"
    );
    p.write(".writ/gc-log.jsonl", &kept);
    let v = p.survival();
    let (kind, reason) = run_kind(&v);
    assert_eq!(
        kind, "full",
        "262: one unrecorded missing seal voids the anchor even when another is recorded ({reason})"
    );
    assert!(!reason.is_empty(), "262: the full run says why");
    assert!(
        info(&v).contains("gc recorded no removal"),
        "262: a note names the unrecorded seal: {}",
        info(&v)
    );
    assert!(
        anchor_key(&p).is_empty(),
        "262: a run that met an unexplained missing seal leaves no anchor"
    );
}

#[test]
fn f260_full_run_forced_when_a_committed_spec_is_uncommitted_again() {
    // No command uncommits a committed spec (`spec reopen` refuses one), so the record is
    // set back by hand: the state a restored backup or a rewritten history leaves.
    assert_forces_full("reopen", "a committed spec uncommitted again", |p| {
        let f = ".writ/specs/sa.json";
        let mut v: Value = serde_json::from_str(&p.read(f)).unwrap();
        v["commit_state"] = Value::from("uncommitted");
        v["commit_hash"] = Value::Null;
        v["committed_at"] = Value::Null;
        p.write(f, &serde_json::to_string_pretty(&v).unwrap());
    });
}

#[test]
fn f260_full_run_forced_when_there_is_no_git_head() {
    assert_forces_full("nogit", "no git HEAD", |p| {
        fs::rename(p.path(".git"), p.path(".git-away")).unwrap();
    });
}

/// The anchor counts only while survival_cache.json's `anchor_key` matches the anchor
/// file's BLAKE3 (CC, 2026-12-13), so deleting the cache with the anchor kept still forces
/// a full run: one new seal after that audits every spec.
#[test]
fn f260_a_removed_cache_with_the_anchor_kept_forces_a_full_run() {
    let p = committed_and_open("cache-gone");
    let _ = fs::remove_file(p.path(CACHE));
    p.write("small.txt", "one\n");
    p.seal("bob", "mid", "small.txt", &[]);
    let (kind, reason) = run_kind(&p.survival());
    assert_eq!(
        kind, "full",
        "260: the cache is gone, so the anchor does not count"
    );
    assert!(!reason.is_empty(), "260: the full run says why");
    let cache: Value = serde_json::from_str(&p.read(CACHE)).unwrap_or(Value::Null);
    assert_eq!(
        cache["specs_audited"], 2,
        "260: every spec with seals was audited (sa and mid): {}",
        cache["specs_audited"]
    );
}

// ── (d) the anchor is written only by a green run with no notes ────────

#[test]
fn f260_the_anchor_is_written_only_by_a_green_run_with_no_notes() {
    // Green, no notes: written.
    let p = committed_and_open("anchor");
    assert!(
        p.path(ANCHOR).exists(),
        "260: a green run with no notes writes {ANCHOR}"
    );
    // Red: not written.
    drop_committed_line(&p);
    let red = verdict(&p.survival_full());
    assert!(!red.green, "fixture: red: {red:?}");
    assert!(!p.path(ANCHOR).exists(), "260: a red run writes no anchor");
    // Green with a note: a committed spec's path that HEAD lacks and git ignores (finish
    // commits gen.txt, then a hand commit untracks it and ignores it). A path only git
    // ignores on an open spec gives no note.
    let q = Project::new("anchor-notes");
    q.write("gen.txt", "generated\n");
    q.seal("dana", "gen", "gen.txt", &[]);
    q.ok(
        "dana",
        &["spec", "done", "gen", "--agent", "dana", "-s", "gen"],
    );
    q.ok("human", &["finish", "-y"]);
    q.git(&["rm", "-q", "--cached", "gen.txt"]);
    q.write(".gitignore", &format!("{}gen.txt\n", q.read(".gitignore")));
    q.git(&["add", ".gitignore"]);
    q.git(&["commit", "-q", "--no-verify", "-m", "stop tracking gen.txt"]);
    let v = q.survival_full();
    // Survival notes are info lines (survival_info), plus any yellow survival finding.
    let notes = v["survival_info"].as_array().map_or(0, |a| a.len())
        + v["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["check"] == "survival" && f["severity"] == "yellow")
            .count();
    assert!(
        verdict(&v).green && notes >= 1,
        "fixture: green with a note: {} {:?}",
        v["survival"],
        v["findings"]
    );
    assert!(
        !q.path(ANCHOR).exists(),
        "260: a green run with notes writes no anchor"
    );
}

// ── (e) the fast tier never reads the anchor ───────────────────────────

/// Sets `rel`'s access time to 2020 (it must exist).
fn age_atime(p: &Project, rel: &str) {
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_577_836_800);
    let f = fs::File::options().write(true).open(p.path(rel)).unwrap();
    f.set_times(fs::FileTimes::new().set_accessed(old)).unwrap();
}

fn atime(p: &Project, rel: &str) -> SystemTime {
    fs::metadata(p.path(rel)).unwrap().accessed().unwrap()
}

/// Guard (holds on f8ddd01, where the file never exists, so the fixture writes a stand
/// in): plain `writ doctor` never opens the anchor. Method: the file's access time (APFS
/// updates it on a read when it is older than the modification time; checked by reading
/// it with `cat` at the end), not timing.
#[test]
fn g260_the_fast_tier_never_reads_the_anchor_file() {
    let p = committed_and_open("fast");
    if !p.path(ANCHOR).exists() {
        p.write(ANCHOR, "{}\n");
    }
    age_atime(&p, ANCHOR);
    let aged = atime(&p, ANCHOR);
    for _ in 0..3 {
        p.writ("human", &["doctor", "--format", "json"]);
    }
    assert_eq!(atime(&p, ANCHOR), aged, "the fast tier opened {ANCHOR}");
    // Control: a read moves the access time on this filesystem.
    Command::new("cat").arg(p.path(ANCHOR)).output().unwrap();
    assert_ne!(
        atime(&p, ANCHOR),
        aged,
        "control: this filesystem does not record reads in atime, so the guard proves nothing"
    );
}

/// The incremental run does read the anchor (so the guard above is about the fast tier).
#[test]
fn f260_the_incremental_run_reads_the_anchor_file() {
    let p = committed_and_open("reads");
    assert!(p.path(ANCHOR).exists(), "260: {ANCHOR} written");
    age_atime(&p, ANCHOR);
    let aged = atime(&p, ANCHOR);
    p.write("small.txt", "one\n");
    p.seal("bob", "mid", "small.txt", &[]);
    p.survival();
    assert_ne!(atime(&p, ANCHOR), aged, "260: the incremental run read it");
}
