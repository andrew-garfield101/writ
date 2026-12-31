//! Finding 311: `writ finish` reset a shared file in the working tree to
//! the committed content, dropping lines that in progress specs had sealed
//! later, and called the differing content "the same".
//!
//! Found by CC landing 8bdbef1: CHANGELOG.md held two later bullets sealed
//! under open specs (upgrade-line-307, notes-interop-5). Two done specs had
//! sealed the file, so finish's seal tree convergence merged them and wrote
//! the merge over the tree and writ's index. The finish plan then compared
//! the committing spec's blob with that merge, found them equal, and printed
//! "Staged files also sealed under open specs (same content)".
//!
//! The rule: finish commits the done specs' content (finding 249) and never
//! writes over a later open seal's bytes in the tree; "same content" only
//! when the bytes are equal; a dry run changes nothing.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const PATH: &str = "shared.txt";
const SPEC_A: &str = "done-a";
const SPEC_A2: &str = "done-a2";
const SPEC_B: &str = "live-b";

const BASE: &str = "one\ntwo\nthree\n";
/// Spec A's sealed content.
const X: &str = "one\ntwo\nthree\nalpha line\n";
/// Spec A2's sealed content (carries A's line, as slice 3 carried 301's).
const X2: &str = "one\ntwo\nthree\nalpha line\nalpha two line\n";
/// Spec B's later seal in the plain case.
const Y: &str = "one\ntwo\nthree\nalpha line\nbravo line\n";
/// Spec B's later seal in the converge case.
const Y2: &str = "one\ntwo\nthree\nalpha line\nalpha two line\nbravo line\n";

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
            std::env::temp_dir().join(format!("writ-f311-{tag}-{}-{nanos}", std::process::id()));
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

    /// Seal `content` on `spec` as `agent`; returns the seal id.
    fn seal(&self, agent: &str, spec: &str, content: &str) -> String {
        self.write(content);
        let text = self.ok(
            agent,
            &[
                "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", PATH,
            ],
        );
        text.split_whitespace()
            .skip_while(|w| *w != "sealed")
            .nth(1)
            .unwrap_or_else(|| panic!("no seal id in:\n{text}"))
            .to_string()
    }

    /// `writ status --format json` without its timestamp: writ's view of
    /// the tree, the specs and the index.
    fn state(&self) -> String {
        self.ok("human", &["status", "--format", "json"])
            .lines()
            .filter(|l| !l.trim_start().starts_with("\"timestamp\""))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn spec_add(&self, agent: &str, id: &str) {
        self.ok(
            agent,
            &["spec", "add", "--id", id, "--title", id, "--claim"],
        );
    }

    fn done(&self, agent: &str, id: &str) {
        self.ok(agent, &["spec", "done", id, "-s", "work", "--agent", agent]);
    }
}

/// A seals X and is done; B seals Y after it and stays open.
fn plain(tag: &str) -> (Project, String) {
    let p = Project::new(tag);
    p.spec_add("alpha", SPEC_A);
    p.seal("alpha", SPEC_A, X);
    p.done("alpha", SPEC_A);
    p.spec_add("bravo", SPEC_B);
    let b = p.seal("bravo", SPEC_B, Y);
    (p, b)
}

/// A seals X, A2 seals X2 on top of it, both done (finish converges them);
/// B seals Y2 after both and stays open. The shape of the 8bdbef1 landing.
fn converge(tag: &str) -> (Project, String) {
    let p = Project::new(tag);
    p.spec_add("alpha", SPEC_A);
    p.seal("alpha", SPEC_A, X);
    p.done("alpha", SPEC_A);
    p.spec_add("alpha2", SPEC_A2);
    p.seal("alpha2", SPEC_A2, X2);
    p.done("alpha2", SPEC_A2);
    p.spec_add("bravo", SPEC_B);
    let b = p.seal("bravo", SPEC_B, Y2);
    (p, b)
}

/// The three finish assertions: the commit holds `committed`; the tree is
/// still `tree` byte for byte; the output names B's seal as staying
/// uncommitted and never says "same content".
fn assert_finish(p: &Project, b_seal: &str, committed: &str, tree: &str) {
    let out = p.writ("human", &["finish", "-y"]);
    let text = combined(&out);
    assert!(out.status.success(), "finish -y:\n{text}");
    assert_eq!(
        p.git(&["show", &format!("HEAD:{PATH}")]),
        committed,
        "311: the commit holds the done specs' content only\n{text}"
    );
    assert_eq!(
        p.read(),
        tree,
        "311: the tree keeps {SPEC_B}'s later line byte for byte\n{text}"
    );
    let short = &b_seal[..b_seal.len().min(12)];
    assert!(
        text.lines()
            .any(|l| l.contains(PATH) && l.contains(short) && l.contains("stays uncommitted")),
        "311: finish names {SPEC_B}'s seal {short} as staying uncommitted:\n{text}"
    );
    assert!(
        !text.contains("same content"),
        "311: the bytes differ, so finish never says \"same content\":\n{text}"
    );
}

/// A dry run changes nothing: not the tree, not git, not writ's view.
fn assert_dry_run_changes_nothing(p: &Project, tree: &str) {
    let head = p.git(&["rev-parse", "HEAD"]);
    let status = p.state();
    let out = p.writ("human", &["finish", "--dry-run"]);
    let text = combined(&out);
    assert!(out.status.success(), "finish --dry-run:\n{text}");
    assert_eq!(
        p.read(),
        tree,
        "311: a dry run leaves the tree alone\n{text}"
    );
    assert_eq!(
        p.git(&["rev-parse", "HEAD"]),
        head,
        "a dry run commits nothing"
    );
    assert_eq!(
        p.state(),
        status,
        "311: a dry run leaves writ's state alone\n{text}"
    );
    assert!(
        !text.contains("same content"),
        "311: the bytes differ, so the dry run never says \"same content\":\n{text}"
    );
}

#[test]
fn f311_finish_keeps_a_later_open_seal_in_the_tree() {
    let (p, b) = plain("plain");
    assert_finish(&p, &b, X, Y);
}

#[test]
fn f311_dry_run_changes_nothing() {
    let (p, _) = plain("plain-dry");
    assert_dry_run_changes_nothing(&p, Y);
}

#[test]
fn f311_converge_keeps_a_later_open_seal_in_the_tree() {
    let (p, b) = converge("conv");
    assert_finish(&p, &b, X2, Y2);
    // The held merge is spent: B's own finish commits B's content.
    p.done("bravo", SPEC_B);
    let text = p.ok("human", &["finish", "-y"]);
    assert_eq!(
        p.git(&["show", &format!("HEAD:{PATH}")]),
        Y2,
        "311: the next finish commits {SPEC_B}'s sealed content\n{text}"
    );
    assert_eq!(p.read(), Y2, "the tree is unchanged\n{text}");
    assert!(
        !p.root.join(".writ/finish_held_merges.json").exists() || !text.contains("merged content"),
        "311: a spent held merge is not applied again\n{text}"
    );
}

#[test]
fn f311_converge_dry_run_changes_nothing() {
    let (p, _) = converge("conv-dry");
    assert_dry_run_changes_nothing(&p, Y2);
}

/// Finding 318: an open spec's seal of the path that is older than the
/// committed content (superseded) is history: finish names no seal as
/// staying uncommitted, and never says "same content", when the tree holds
/// exactly what it commits. Found by CC landing batches 4 and 5: the auto
/// spec's 16:50 seal of doctor.rs and repo.rs was named as "sealed it
/// later, and that stays uncommitted" while the tree equalled HEAD.
#[test]
fn f318_an_older_open_seal_is_never_named_as_staying_uncommitted() {
    let p = Project::new("older");
    p.spec_add("bravo", SPEC_B);
    let b = p.seal("bravo", SPEC_B, X);
    p.spec_add("alpha", SPEC_A);
    p.seal("alpha", SPEC_A, X2);
    p.done("alpha", SPEC_A);
    let out = p.writ("human", &["finish", "-y"]);
    let text = combined(&out);
    assert!(out.status.success(), "finish -y:\n{text}");
    assert_eq!(
        p.git(&["show", &format!("HEAD:{PATH}")]),
        X2,
        "the commit holds {SPEC_A}'s content\n{text}"
    );
    assert_eq!(p.read(), X2, "the tree equals the commit\n{text}");
    let short = &b[..b.len().min(12)];
    assert!(
        !text.contains("stays uncommitted"),
        "318: nothing stays uncommitted:\n{text}"
    );
    assert!(
        !text.contains(short),
        "318: {SPEC_B}'s older seal {short} is not named:\n{text}"
    );
    assert!(!text.contains("same content"), "318:\n{text}");
}
