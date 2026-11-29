//! Finding 249 (0.4.7 plan item 15): a path sealed by both a done spec and
//! an in progress spec is committed by `writ finish` at the done spec's last
//! sealed content, and finish says so in one line; the working tree keeps
//! the in progress spec's later content. If that content cannot be produced
//! the path is left out with the reason (not asserted here).
//!
//! Found by CC landing 8c21c6d: finish committed doctor_047.rs at its
//! working tree content, which carried Amis's later edits sealed under his
//! in progress spec; finish_audit caught it ("superseded by a later seal:
//! 9; LOST: 0"). Assertion written before the code (retro rule 1), ignored
//! with the finding number until it lands.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const PATH: &str = "shared.txt";
const SPEC_A: &str = "done-a";
const SPEC_B: &str = "live-b";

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
            std::env::temp_dir().join(format!("writ-f249-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "writ-test"]);
        p.git(&["config", "user.email", "writ-test@localhost"]);
        fs::write(p.root.join(".gitignore"), ".writ/\n").unwrap();
        fs::write(p.root.join(".writignore"), ".writ\n.git\n").unwrap();
        p.write(BASE);
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok("setup", &["init", "-y", "--bare"]);
        p
    }

    fn write(&self, content: &str) {
        fs::write(self.root.join(PATH), content).unwrap();
    }

    fn read(&self) -> String {
        fs::read_to_string(self.root.join(PATH)).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}:\n{}", combined(&out));
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    fn writ(&self, agent: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_writ"))
            .args(args)
            .current_dir(&self.root)
            .env("WRIT_AGENT_ID", agent)
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("WRIT_FORMAT")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, agent: &str, args: &[&str]) -> String {
        let out = self.writ(agent, args);
        let text = combined(&out);
        assert!(out.status.success(), "writ {args:?} as {agent}:\n{text}");
        text
    }

    fn seal(&self, agent: &str, spec: &str) {
        self.ok(
            agent,
            &[
                "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", PATH,
            ],
        );
    }
}

const BASE: &str = "one\ntwo\nthree\n";
/// Spec A's last sealed content of the path.
const X: &str = "one\ntwo\nthree\nalpha line\n";
/// Spec B's later seal of the same path (keeps A's line: no refusal).
const Y: &str = "one\ntwo\nthree\nalpha line\nbravo line\n";

/// Spec A (alpha) seals X and is done; spec B (bravo) seals Y on the same
/// path after it and stays in progress; the working tree is Y.
fn two_specs_one_path(tag: &str) -> Project {
    let p = Project::new(tag);
    p.ok(
        "alpha",
        &["spec", "add", "--id", SPEC_A, "--title", SPEC_A, "--claim"],
    );
    p.write(X);
    p.seal("alpha", SPEC_A);
    p.ok(
        "alpha",
        &[
            "spec",
            "done",
            SPEC_A,
            "-s",
            "alpha work",
            "--agent",
            "alpha",
        ],
    );
    p.ok(
        "bravo",
        &["spec", "add", "--id", SPEC_B, "--title", SPEC_B, "--claim"],
    );
    p.write(Y);
    p.seal("bravo", SPEC_B);
    assert_eq!(p.read(), Y, "fixture: the working tree is Y");
    p
}

#[test]
#[ignore = "finding 249: finish commits the working tree content of a path a later in progress seal changed (0.4.7 item 15, Amis)"]
fn f249_finish_commits_the_done_specs_sealed_content_and_says_so_in_one_line() {
    let p = two_specs_one_path("commit-x");
    let before = p.git(&["rev-parse", "HEAD"]);
    let out = p.writ("human", &["finish", "-y"]);
    let text = combined(&out);
    assert!(out.status.success(), "finish -y:\n{text}");
    assert_ne!(
        p.git(&["rev-parse", "HEAD"]),
        before,
        "finish committed: {text}"
    );

    let committed = p.git(&["show", &format!("HEAD:{PATH}")]);
    assert_eq!(
        committed, X,
        "249: the commit has {SPEC_A}'s last sealed content (X), not {SPEC_B}'s later seal (Y)\n{text}"
    );
    assert_eq!(p.read(), Y, "249: the working tree stays at Y");
    assert!(
        p.git(&["status", "--porcelain", "--", PATH]).contains(PATH),
        "249: Y is still uncommitted work after the finish"
    );

    // One line says so, naming the path and both specs.
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| l.contains(PATH) && l.contains(SPEC_A) && l.contains(SPEC_B))
        .collect();
    assert_eq!(
        lines.len(),
        1,
        "249: finish says in one line that {PATH} was committed at {SPEC_A}'s sealed content \
         while {SPEC_B} sealed it later:\n{text}"
    );
}
