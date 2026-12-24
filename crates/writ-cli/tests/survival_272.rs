//! Finding 272 (0.4.7 plan item 22): a hand commit that drops a sealed line
//! from a file the seal added reads green. Assertions written before the
//! code (retro rule 1); failing tests are `#[ignore]`d with 272.
//!
//! Found by Bri (2026-12-23) while writing the 262 gap tests, on the tree
//! binary at 3de6510: `g.txt` is committed by hand after `writ init`, so
//! writ's baseline lacks it and carol's seal records it as added (`+
//! g.txt`). Carol appends one line, seals, `spec done`, `finish -y`; a hand
//! commit (`--no-verify`) then removes the line. `writ doctor --survival`
//! says "survival green"; the only trace is the yellow "1 file(s) last
//! sealed on committed spec 'sc' differ from git HEAD". The same drop in a
//! file the baseline has (end of file or mid file) reads red. No gc is
//! involved (the control without gc is green too).
//!
//! Rule: survival judges a seal's added lines the same whether the seal
//! modified the file or added it; the dropped line is lost, red, on the full
//! and the incremental run, and the loss names the file and the seal.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::Value;

const CACHE: &str = ".writ/survival_cache.json";
const ANCHOR: &str = ".writ/survival_anchor.json";
const LINE: &str = "carol owns this line\n";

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
    /// `f.txt` (40 lines) and, when `g_before_init`, `g.txt` (10 lines) are
    /// committed before `writ init`; otherwise `g.txt` is added by a hand
    /// commit after init (the 272 shape).
    fn new(tag: &str, g_before_init: bool) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-s272-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        p.write("f.txt", &lines(40));
        if g_before_init {
            p.write("g.txt", &lines(10));
        }
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "fixture"]);
        p.ok("human", &["init", "-y", "--bare"]);
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "--no-verify", "-m", "writ init"]);
        if !g_before_init {
            p.write("g.txt", &lines(10));
            p.git(&["add", "g.txt"]);
            p.git(&["commit", "-q", "--no-verify", "-m", "g by hand"]);
        }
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

    fn survival(&self) -> Value {
        let out = self.writ("human", &["doctor", "--survival", "--format", "json"]);
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("doctor --survival is not JSON ({e}):\n{}", text(&out)))
    }

    fn survival_full(&self) -> Value {
        let _ = fs::remove_file(self.path(CACHE));
        let _ = fs::remove_file(self.path(ANCHOR));
        self.survival()
    }

    fn pause(&self) {
        std::thread::sleep(Duration::from_millis(1100));
    }

    /// Carol's committed spec `sc`: `edit` changes `rel`, she seals it,
    /// marks it done, and finishes. Returns her seal's id.
    fn carol_commits(&self, rel: &str, edit: impl Fn(&str) -> String) -> String {
        self.write(rel, &edit(&self.read(rel)));
        self.ok(
            "carol",
            &["spec", "add", "--id", "sc", "--title", "sc", "--claim"],
        );
        self.ok(
            "carol",
            &[
                "seal", "-s", "work", "--agent", "carol", "--spec", "sc", "--paths", rel,
            ],
        );
        self.ok(
            "carol",
            &["spec", "done", "sc", "--agent", "carol", "-s", "done"],
        );
        self.ok("human", &["finish", "-y"]);
        let spec: Value = serde_json::from_str(&self.read(".writ/specs/sc.json")).unwrap();
        spec["sealed_by"][0].as_str().unwrap().to_string()
    }

    /// A hand commit (`--no-verify`) that removes carol's line from `rel`.
    fn drop_by_hand(&self, rel: &str) {
        let before = self.read(rel);
        assert!(before.contains(LINE), "fixture: {rel} has carol's line");
        self.write(rel, &before.replace(LINE, ""));
        self.git(&[
            "commit",
            "-q",
            "-am",
            "drop a line outside writ",
            "--no-verify",
        ]);
    }
}

fn append(s: &str) -> String {
    format!("{s}{LINE}")
}

fn mid(s: &str) -> String {
    s.replacen("line 5\n", &format!("line 5\n{LINE}"), 1)
}

struct Verdict {
    lost: usize,
    green: bool,
    said: String,
}

fn verdict(v: &Value) -> Verdict {
    let s = v["survival"].as_str().unwrap_or_default();
    let lost = s
        .split("survival red: ")
        .nth(1)
        .and_then(|r| r.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let findings: Vec<String> = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| f.to_string())
        .collect();
    Verdict {
        lost,
        green: s.contains("survival green"),
        said: format!("{s}\n{}", findings.join("\n")),
    }
}

fn kind(v: &Value) -> String {
    v["survival_run"]["kind"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The run is red, one line lost, and it names the file and the seal.
fn assert_red_naming(v: &Value, what: &str, rel: &str, seal: &str) {
    let w = verdict(v);
    assert!(
        w.lost >= 1 && !w.green,
        "{what}: carol's dropped line in {rel} is lost, red: {}",
        v["survival"]
    );
    assert!(
        w.said.contains(rel) && w.said.contains(&seal[..12]),
        "{what}: the loss names {rel} and seal {}:\n{}",
        &seal[..12],
        w.said
    );
}

/// The 272 shape, up to the hand commit. Returns carol's seal.
fn added_file_drop(tag: &str) -> (Project, String) {
    let p = Project::new(tag, false);
    let seal = p.carol_commits("g.txt", append);
    p.pause();
    p.drop_by_hand("g.txt");
    (p, seal)
}

// ── The finding ────────────────────────────────────────────────────────

/// Bri's exact repro: the first `doctor --survival` after the drop.
#[test]
fn f272_dropping_a_sealed_line_from_a_file_the_seal_added_reads_red() {
    let (p, seal) = added_file_drop("repro");
    let v = p.survival();
    assert_red_naming(&v, "272", "g.txt", &seal);
}

#[test]
fn f272_the_full_run_reads_red() {
    let (p, seal) = added_file_drop("full");
    let v = p.survival_full();
    assert_eq!(kind(&v), "full", "fixture: a full run");
    assert_red_naming(&v, "272 full", "g.txt", &seal);
}

/// A green run after carol's finish writes the anchor; the drop is then
/// read by an incremental run.
#[test]
fn f272_the_incremental_run_reads_red() {
    let p = Project::new("incremental", false);
    let seal = p.carol_commits("g.txt", append);
    let first = p.survival();
    assert!(
        verdict(&first).green,
        "fixture: green before the drop: {}",
        first["survival"]
    );
    p.pause();
    p.drop_by_hand("g.txt");
    let v = p.survival();
    assert_eq!(
        kind(&v),
        "incremental",
        "fixture: an incremental run: {}",
        v["survival_run"]
    );
    assert_red_naming(&v, "272 incremental", "g.txt", &seal);
}

// ── Guards: the same drop in a file the baseline has reads red today ───

/// Guard (passes on 3de6510): g.txt committed before `writ init`, carol
/// appends at the end of the file; the drop is red on the first run and on
/// a full run, naming g.txt and the seal.
#[test]
fn g272_pre_init_file_end_of_file_drop_reads_red() {
    let p = Project::new("pre-eof", true);
    let seal = p.carol_commits("g.txt", append);
    p.pause();
    p.drop_by_hand("g.txt");
    assert_red_naming(&p.survival(), "pre init, end of file", "g.txt", &seal);
    assert_red_naming(
        &p.survival_full(),
        "pre init, end of file, full",
        "g.txt",
        &seal,
    );
}

/// Guard (passes on 3de6510): the same, the line inserted mid file.
#[test]
fn g272_pre_init_file_mid_file_drop_reads_red() {
    let p = Project::new("pre-mid", true);
    let seal = p.carol_commits("g.txt", mid);
    p.pause();
    p.drop_by_hand("g.txt");
    assert_red_naming(&p.survival(), "pre init, mid file", "g.txt", &seal);
    assert_red_naming(
        &p.survival_full(),
        "pre init, mid file, full",
        "g.txt",
        &seal,
    );
}
