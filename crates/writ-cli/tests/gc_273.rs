//! Finding 273: `writ gc run --committed` said "0 seal(s) archived to gc-log.jsonl" after
//! archiving seals: the count it printed was the number of lifecycle transitions. The
//! message and `--format json`'s `seals_archived` now say how many seals it archived.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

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
    /// A git repo with writ and spec `sa` committed by `writ finish` after `seals` seals.
    fn committed(tag: &str, seals: usize) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-g273-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join("a.txt"), "one\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "fixture"]);
        p.ok(&["init", "-y", "--bare"]);
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "--no-verify", "-m", "writ init"]);
        p.ok(&["spec", "add", "--id", "sa", "--title", "sa", "--claim"]);
        for i in 0..seals {
            fs::write(p.root.join("a.txt"), format!("one\nalpha {i}\n")).unwrap();
            p.ok(&[
                "seal", "-s", "work", "--agent", "alpha", "--spec", "sa", "--paths", "a.txt",
            ]);
        }
        p.ok(&["spec", "done", "sa", "--agent", "alpha", "-s", "done"]);
        p.ok(&["finish", "-y"]);
        p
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

    fn ok(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_writ"))
            .args(args)
            .current_dir(&self.root)
            .env("WRIT_AGENT_ID", "alpha")
            .env_remove("WRIT_FORMAT")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "writ {args:?}:\n{}", text(&out));
        text(&out)
    }

    fn archived_lines(&self) -> usize {
        fs::read_to_string(self.root.join(".writ/gc-log.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count()
    }
}

#[test]
fn f273_gc_run_committed_names_the_seals_it_archived() {
    let p = Project::committed("human", 2);
    let out = p.ok(&["gc", "run", "--committed", "--keep-days", "0", "--yes"]);
    let n = p.archived_lines();
    assert!(n >= 2, "fixture: gc archived both seals ({n})");
    assert!(
        out.contains(&format!("{n} seal(s) archived to gc-log.jsonl")),
        "273: the message says {n} seal(s) archived:\n{out}"
    );
}

#[test]
fn f273_gc_run_committed_json_counts_the_seals_it_archived() {
    let p = Project::committed("json", 2);
    let out = p.ok(&[
        "gc",
        "run",
        "--committed",
        "--keep-days",
        "0",
        "--yes",
        "--format",
        "json",
    ]);
    let n = p.archived_lines();
    let start = out.find('{').expect("JSON on stdout");
    let v: serde_json::Value = serde_json::Deserializer::from_str(&out[start..])
        .into_iter::<serde_json::Value>()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(
        v["seals_archived"].as_u64(),
        Some(n as u64),
        "273: seals_archived is the number archived: {v}"
    );
}
