//! Finding 262: `writ log --all` lists the seals that remain after `gc run --committed`
//! and says on stderr how many the history names that the store no longer holds: removed
//! by gc (recorded in `.writ/gc-log.jsonl`) or gone with no gc record. stdout is the log
//! alone, so `--format json` stays parseable.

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
    /// A git repo with writ, spec `sa` sealed, done and finished, and spec `sb` open
    /// with one seal.
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-l262-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join("a.txt"), "one\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "fixture"]);
        p.ok("human", &["init", "-y", "--bare"]);
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "--no-verify", "-m", "writ init"]);
        fs::write(p.root.join("a.txt"), "one\nalpha\n").unwrap();
        p.seal("alpha", "sa", "a.txt");
        p.ok(
            "alpha",
            &["spec", "done", "sa", "--agent", "alpha", "-s", "done"],
        );
        p.ok("human", &["finish", "-y"]);
        fs::write(p.root.join("b.txt"), "bravo\n").unwrap();
        p.seal("bravo", "sb", "b.txt");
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

    fn seal(&self, agent: &str, spec: &str, rel: &str) {
        self.ok(
            agent,
            &["spec", "add", "--id", spec, "--title", spec, "--claim"],
        );
        self.ok(
            agent,
            &[
                "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", rel,
            ],
        );
    }

    fn seal_ids(&self) -> Vec<String> {
        fs::read_dir(self.root.join(".writ/seals"))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| {
                e.file_name()
                    .to_string_lossy()
                    .trim_end_matches(".json")
                    .to_string()
            })
            .collect()
    }

    /// `writ log --all --format json`: (exit ok, stdout, stderr).
    fn log_all(&self) -> (bool, String, String) {
        let out = self.writ("human", &["log", "--all", "--format", "json"]);
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

#[test]
fn f262_log_all_after_gc_names_the_removed_seals_on_stderr() {
    let p = Project::new("gc");
    let before = p.seal_ids().len();
    p.ok(
        "human",
        &["gc", "run", "--committed", "--keep-days", "0", "--yes"],
    );
    assert!(
        p.seal_ids().len() < before,
        "fixture: gc removed a committed seal"
    );
    let (ok, stdout, stderr) = p.log_all();
    assert!(ok, "262: log --all after gc succeeds: {stderr}");
    assert!(
        stderr.contains("removed by `writ gc run --committed`") && stderr.contains("gc-log.jsonl"),
        "262: stderr names the seals gc removed: {stderr}"
    );
    assert!(
        serde_json::from_str::<serde_json::Value>(&stdout).is_ok(),
        "262: stdout is still the JSON log alone: {stdout}"
    );
    assert!(!stdout.contains("note:"), "262: the note is not on stdout");
}

#[test]
fn f262_log_all_names_a_seal_gone_with_no_gc_record() {
    let p = Project::new("unexplained");
    let first = p
        .seal_ids()
        .into_iter()
        .find(|id| {
            fs::read_to_string(p.root.join(format!(".writ/seals/{id}.json")))
                .unwrap()
                .contains("\"spec_id\": \"sa\"")
        })
        .expect("fixture: sa's seal");
    fs::remove_file(p.root.join(format!(".writ/seals/{first}.json"))).unwrap();
    let (ok, _, stderr) = p.log_all();
    assert!(ok, "262: log --all with a missing seal succeeds: {stderr}");
    assert!(
        stderr.contains("gc recorded no removal"),
        "262: stderr says no gc record explains it: {stderr}"
    );
}

#[test]
fn g262_log_all_with_every_seal_present_prints_no_note() {
    let p = Project::new("clean");
    let (ok, _, stderr) = p.log_all();
    assert!(ok);
    assert!(
        !stderr.contains("note:"),
        "262: no note when nothing is missing: {stderr}"
    );
}
