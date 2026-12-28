//! Finding 293: `writ init -y` on a repository that already has writ never
//! suggests `git checkout -- .`, which would revert the hooks init just
//! rewrote and any sealed, uncommitted work. And (Bri, 0.4.6) version_skew
//! says which side is newer: hooks written by a newer writ are never called
//! older, and the fix is to upgrade writ, not `writ init -y`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    Command::new(program)
        .args(args)
        .current_dir(dir)
        .env_remove("WRIT_AGENT_ID")
        .env_remove("WRIT_DIR")
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("GIT_AUTHOR_NAME", "f")
        .env("GIT_AUTHOR_EMAIL", "f@example.invalid")
        .env("GIT_COMMITTER_NAME", "f")
        .env("GIT_COMMITTER_EMAIL", "f@example.invalid")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn writ(dir: &Path, args: &[&str]) -> Output {
    run(dir, env!("CARGO_BIN_EXE_writ"), args)
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Two tests in one process could otherwise build the same name: macOS
/// gives `SystemTime` microsecond resolution, so two threads can read the
/// same nanos (the CI failure on 679d63d).
static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Run git in `dir`; on failure the assert shows git's own output.
fn git_ok(dir: &Path, args: &[&str]) {
    let o = run(dir, "git", args);
    assert!(o.status.success(), "git {args:?} failed:\n{}", text(&o));
}

/// A git repository with `writ init -y` run and its files committed.
fn project() -> (Dir, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("writ-293-{}-{n}-{nanos}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let d = Dir(root.clone());
    git_ok(&root, &["init", "-q", "-b", "main"]);
    fs::write(root.join("app.py"), "print('hi')\n").unwrap();
    git_ok(&root, &["add", "-A"]);
    git_ok(&root, &["commit", "-q", "-m", "base"]);
    let o = writ(&root, &["init", "-y"]);
    assert!(o.status.success(), "{}", text(&o));
    git_ok(&root, &["add", "-A"]);
    git_ok(&root, &["commit", "-q", "--no-verify", "-m", "writ init"]);
    (d, root)
}

#[test]
fn f293_init_rerun_with_changes_never_suggests_reverting_the_tree() {
    let (_d, root) = project();
    fs::write(root.join("app.py"), "print('hi')\nprint('work')\n").unwrap();
    let o = writ(&root, &["init", "-y"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(
        t.contains("changed since last git commit"),
        "fixture: the rerun sees the changed file:\n{t}"
    );
    assert!(
        !t.contains("git checkout"),
        "293: no revert suggestion:\n{t}"
    );
    assert!(
        t.contains("writ status"),
        "293: points to writ status:\n{t}"
    );
    assert_eq!(
        fs::read_to_string(root.join("app.py")).unwrap(),
        "print('hi')\nprint('work')\n"
    );
}

/// Stale generated text written by a newer writ: version_skew says newer,
/// never older, and offers no `writ init -y`.
#[test]
fn version_skew_with_hooks_from_a_newer_writ_says_newer_and_suggests_upgrading() {
    let (_d, root) = project();
    let vt = root.join(".writ/version.toml");
    let v = fs::read_to_string(&vt).unwrap();
    assert!(
        v.contains("generated_by"),
        "init records generated_by:\n{v}"
    );
    let v: String = v
        .lines()
        .map(|l| {
            if l.starts_with("generated_by") {
                "generated_by = \"99.0.0\"".to_string()
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&vt, v + "\n").unwrap();
    // A managed block that differs from this writ's.
    let claude = root.join("CLAUDE.md");
    let c = fs::read_to_string(&claude).unwrap();
    fs::write(
        &claude,
        c.replace("This project uses writ.", "This project uses writ, newer."),
    )
    .unwrap();
    let o = writ(&root, &["doctor", "--format", "json"]);
    let v: serde_json::Value =
        serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(&o)));
    let f = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["check"] == "version_skew")
        .unwrap_or_else(|| panic!("a version_skew finding: {v:#}"));
    let msg = f["message"].as_str().unwrap();
    assert!(
        msg.contains("newer than this writ") && !msg.contains("older"),
        "{msg}"
    );
    assert!(msg.contains("upgrade writ"), "{msg}");
    assert!(f["fix_command"].is_null(), "no writ init -y: {f}");
}
