//! Finding 250 (0.4.7 item 2): the override line on an `--allow-removals`
//! seal says what happened. Assertions written before the code (retro rule
//! 1); the failing test is `#[ignore]`d with the finding number.
//!
//! CC's ruling on scope (2026-11-29, from Amis's read of repo.rs): two kinds.
//! - Foreign line kind (the sealer removes lines another spec sealed, the
//!   241 repro shape): "<sealer> kept its own version of <path> and removed
//!   N line(s) sealed by <agent> after being told (seal ...)". Today it says
//!   "<sealer> accepted <agent>'s version", the opposite of what happened.
//!   The refusal already offers "keep your version and record the removal".
//! - Own line kind (the sealer's own sealed lines are gone because another
//!   agent's version is on disk and the sealer seals it): "<sealer> accepted
//!   <agent>'s version of <path> after being told" is true and stays, and so
//!   does the refusal's offer line "accept <agent>'s version of <path>".
//! Neither kind prints the other's sentence.
//!
//! Where the sentence is read: the `override:` line `writ seal` prints and
//! the receipt's override section (`writ handoff --format receipt`, the text
//! finish puts in the commit body). `writ show` prints no override line on
//! 8327580, so it is not asserted here.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

const PATH: &str = "shared.txt";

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

fn numbered(edits: &[(usize, &str)]) -> String {
    (0..40)
        .map(|i| match edits.iter().find(|(k, _)| *k == i) {
            Some((_, s)) => format!("line {i} {s}\n"),
            None => format!("line {i}\n"),
        })
        .collect()
}

impl Project {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-o250-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join(".gitignore"), ".writ/\n").unwrap();
        p.write(&numbered(&[]));
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok("human", &["init", "-y", "--bare"]);
        p
    }

    fn write(&self, content: &str) {
        fs::write(self.root.join(PATH), content).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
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

    fn claim(&self, agent: &str, spec: &str) {
        self.ok(
            agent,
            &["spec", "add", "--id", spec, "--title", spec, "--claim"],
        );
    }

    fn seal(&self, agent: &str, spec: &str, extra: &[&str]) -> Output {
        let mut args = vec![
            "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", PATH,
        ];
        args.extend_from_slice(extra);
        self.writ(agent, &args)
    }

    /// The receipt from the first seal (the import) to now.
    fn receipt(&self) -> String {
        let out = self.writ(
            "human",
            &["log", "--all", "--format", "json", "--limit", "500"],
        );
        let seals: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let first = seals.as_array().unwrap().last().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        self.ok(
            "human",
            &["handoff", "--since", &first, "--format", "receipt"],
        )
    }

    /// The `[seal] foreign_line_check = false` fixture switch for one
    /// command (ruling 183), then back to the file as it was.
    fn without_foreign_check<T>(&self, f: impl FnOnce() -> T) -> T {
        let cfg = self.root.join(".writ/config.toml");
        let before = fs::read_to_string(&cfg).unwrap();
        fs::write(
            &cfg,
            format!("{before}\n[seal]\nforeign_line_check = false\n"),
        )
        .unwrap();
        let out = f();
        fs::write(&cfg, before).unwrap();
        out
    }
}

/// Lines of `out` that carry an override sentence.
fn override_lines(out: &str) -> Vec<String> {
    out.lines()
        .filter(|l| l.contains("after being told"))
        .map(|l| l.trim().to_string())
        .collect()
}

#[test]
#[ignore = "finding 250: a foreign line override says '<sealer> accepted <other>'s version' (0.4.7 item 2, Amis)"]
fn f250_foreign_line_override_says_kept_its_own_version_and_removed_their_lines() {
    let p = Project::new("foreign");
    p.claim("bravo", "sb");
    p.write(&numbered(&[(30, "B")]));
    let out = p.seal("bravo", "sb", &[]);
    assert!(out.status.success(), "fixture: bravo seals: {}", text(&out));
    // human writes from a stale read: its own line 2, no line 30 B.
    p.claim("human", "sh");
    p.write(&numbered(&[(2, "H")]));
    let refused = p.seal("human", "sh", &[]);
    let told = text(&refused);
    assert!(!refused.status.success(), "fixture: refused: {told}");
    assert!(
        told.contains("keep your version and record the removal"),
        "250: the foreign refusal offers keep and record: {told}"
    );
    assert!(
        !told.contains("accept bravo's version"),
        "250: the foreign refusal does not offer accepting bravo's version: {told}"
    );

    let sealed = p.seal("human", "sh", &["--allow-removals", PATH]);
    let said = text(&sealed);
    assert!(sealed.status.success(), "the override seals: {said}");
    let want = format!(
        "human kept its own version of {PATH} and removed 1 line(s) sealed by bravo after being told (seal "
    );
    for (what, out) in [("seal output", said.clone()), ("receipt", p.receipt())] {
        let lines = override_lines(&out);
        assert!(
            lines.iter().any(|l| l.contains(&want)),
            "250: the {what} says {want:?}; override lines: {lines:?}\n{out}"
        );
        assert!(
            !out.contains("accepted bravo's version"),
            "250: the {what} does not say human accepted bravo's version:\n{out}"
        );
    }
}

/// Guard (passes on 8327580 and must keep passing): the own line kind keeps
/// "accepted <other>'s version", on the refusal's offer line, the seal
/// output and the receipt, and never says "kept its own version".
#[test]
fn g250_own_line_override_still_says_accepted_their_version() {
    let p = Project::new("own");
    p.claim("a", "sa");
    p.claim("b", "sb");
    p.write(&numbered(&[(2, "A")]));
    assert!(p.seal("a", "sa", &[]).status.success(), "fixture: a seals");
    // The seal times must differ for the own line check to see b's seal as
    // "since" a's (1 s granularity in the shapes that matter).
    std::thread::sleep(Duration::from_millis(1100));
    // b's version on disk drops a's line; the fixture switch lets b seal it
    // (with the check on, b's seal is the foreign kind above).
    p.write(&numbered(&[(30, "B")]));
    let b = p.without_foreign_check(|| p.seal("b", "sb", &[]));
    assert!(b.status.success(), "fixture: b seals: {}", text(&b));
    std::thread::sleep(Duration::from_millis(1100));
    p.write(&numbered(&[(10, "A2"), (30, "B")]));
    let refused = p.seal("a", "sa", &[]);
    let told = text(&refused);
    assert!(
        !refused.status.success(),
        "fixture: a's own line refusal: {told}"
    );
    assert!(
        told.contains(&format!("accept b's version of {PATH}")),
        "the own line refusal keeps its offer line: {told}"
    );

    let sealed = p.seal("a", "sa", &["--allow-removals", PATH]);
    let said = text(&sealed);
    assert!(sealed.status.success(), "the override seals: {said}");
    let want = format!("a accepted b's version of {PATH} after being told (seal ");
    for (what, out) in [("seal output", said.clone()), ("receipt", p.receipt())] {
        assert!(
            override_lines(&out).iter().any(|l| l.contains(&want)),
            "the {what} says {want:?}:\n{out}"
        );
        assert!(
            !out.contains("kept its own version"),
            "the own line kind never says 'kept its own version':\n{out}"
        );
    }
}
