//! Finding 310: `writ seal --spec B --paths f` on a file whose newest seal,
//! with the same content, sits on another spec said "nothing to seal: ...
//! the state is already clear" and exited 0, so the work stayed on the
//! wrong spec with no word. Found by Djo: two script edits the hook sealed
//! under book-git-notes could not be resealed under check-finish-notes.
//!
//! The rule: an unchanged reseal to a different spec succeeds as a
//! reattribution and says "sealed <id> under <spec>: same content as seal
//! <other> (spec <other spec>)". With `--spec` given and nothing sealed,
//! the seal exits 1 with the plain line, except when the path's newest seal
//! is already on that spec (finding 114: a doctor fix run twice is clear).

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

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
            std::env::temp_dir().join(format!("writ-f310-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "writ-test"]);
        p.git(&["config", "user.email", "writ-test@localhost"]);
        fs::write(p.root.join(".gitignore"), ".writ/\n").unwrap();
        fs::write(p.root.join(".writignore"), ".writ\n.git\n").unwrap();
        fs::write(p.root.join("f.sh"), "base\n").unwrap();
        fs::write(p.root.join("g.sh"), "untouched\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok(&["init", "-y", "--bare"]);
        p.ok(&[
            "spec", "add", "--id", "wrong", "--title", "wrong", "--claim",
        ]);
        fs::write(p.root.join("f.sh"), "base\nedited\n").unwrap();
        p.ok(&[
            "seal", "-s", "work", "--agent", "djo", "--spec", "wrong", "--paths", "f.sh",
        ]);
        p.ok(&[
            "spec", "add", "--id", "right", "--title", "right", "--claim",
        ]);
        p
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

    fn writ(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_writ"))
            .args(args)
            .current_dir(&self.root)
            .env("WRIT_AGENT_ID", "djo")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("WRIT_FORMAT")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.writ(args);
        let text = combined(&out);
        assert!(out.status.success(), "writ {args:?}:\n{text}");
        text
    }

    /// `(seal id, paths)` of each seal on `spec`, newest first.
    fn seals(&self, spec: &str) -> Vec<(String, Vec<String>)> {
        let text = self.ok(&["log", "--spec", spec, "--format", "json"]);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["id"].as_str().unwrap().to_string(),
                    s["changes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|c| c["path"].as_str().unwrap().to_string())
                        .collect(),
                )
            })
            .collect()
    }
}

#[test]
fn f310_an_unchanged_reseal_to_another_spec_is_a_reattribution() {
    let p = Project::new("move");
    let wrong = p.seals("wrong")[0].0.clone();
    let out = p.writ(&[
        "seal", "-s", "move it", "--agent", "djo", "--spec", "right", "--paths", "f.sh",
    ]);
    let text = combined(&out);
    assert!(out.status.success(), "310: the reseal succeeds:\n{text}");
    let right = p.seals("right");
    assert_eq!(right.len(), 1, "310: one seal on the named spec:\n{text}");
    assert_eq!(right[0].1, vec!["f.sh".to_string()], "it holds the path");
    let expected = format!(
        "sealed {} under right: same content as seal {} (spec wrong)",
        &right[0].0[..12],
        &wrong[..12]
    );
    assert!(
        text.contains(&expected),
        "310: the seal says it is a reattribution: {expected:?}\n{text}"
    );
    assert!(!text.contains("already clear"), "{text}");
}

#[test]
fn f310_nothing_sealed_with_spec_exits_1() {
    let p = Project::new("none");
    let out = p.writ(&[
        "seal", "-s", "nothing", "--agent", "djo", "--spec", "right", "--paths", "g.sh",
    ]);
    let text = combined(&out);
    assert_eq!(
        out.status.code(),
        Some(1),
        "310: --spec given and nothing sealed exits 1:\n{text}"
    );
    assert!(
        text.contains("nothing to seal") && text.contains("g.sh"),
        "the plain line names the path:\n{text}"
    );
    assert!(p.seals("right").is_empty(), "nothing was sealed");
}

#[test]
fn f310_guard_a_reseal_to_the_same_spec_is_still_clear() {
    // Finding 114: a doctor seal fix run twice finds the state clear.
    let p = Project::new("same");
    let before = p.seals("wrong").len();
    let out = p.writ(&[
        "seal", "-s", "again", "--agent", "djo", "--spec", "wrong", "--paths", "f.sh",
    ]);
    let text = combined(&out);
    assert!(out.status.success(), "114: still success:\n{text}");
    assert!(text.contains("already clear"), "{text}");
    assert_eq!(p.seals("wrong").len(), before, "no new seal");
}
