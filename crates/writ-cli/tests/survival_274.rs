//! Finding 274: once `gc run --committed` removed every seal the history reaches, a full
//! `writ doctor --survival` said "survival not run" although it had just run, and the next
//! run said its kind was "cached" under that same "not run" headline. A run that happened
//! says what it found.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::Value;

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
    /// Spec `sa` sealed, done and finished, then `gc run --committed`: no seal of the
    /// history is left in the store.
    fn all_gcd(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-s274-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join("f.txt"), "l1\nl2\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "fixture"]);
        p.ok(&["init", "-y", "--bare"]);
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "--no-verify", "-m", "writ init"]);
        fs::write(p.root.join("f.txt"), "l1\nalpha owns this line\nl2\n").unwrap();
        p.ok(&["spec", "add", "--id", "sa", "--title", "sa", "--claim"]);
        p.ok(&[
            "seal", "-s", "work", "--agent", "alpha", "--spec", "sa", "--paths", "f.txt",
        ]);
        p.ok(&["spec", "done", "sa", "--agent", "alpha", "-s", "done"]);
        p.ok(&["finish", "-y"]);
        p.ok(&["gc", "run", "--committed", "--keep-days", "0", "--yes"]);
        let log = p.writ(&["log", "--all", "--format", "json"]);
        assert!(
            String::from_utf8_lossy(&log.stderr).contains("removed by `writ gc run --committed`"),
            "fixture: gc removed the history's seals: {}",
            text(&log)
        );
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

    fn writ(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_writ"))
            .args(args)
            .current_dir(&self.root)
            .env("WRIT_AGENT_ID", "alpha")
            .env_remove("WRIT_FORMAT")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.writ(args);
        assert!(out.status.success(), "writ {args:?}:\n{}", text(&out));
        text(&out)
    }

    fn survival(&self) -> Value {
        let out = self.writ(&["doctor", "--survival", "--format", "json"]);
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("doctor --survival is not JSON ({e}):\n{}", text(&out)))
    }
}

#[test]
fn f274_a_full_run_after_every_seal_is_gcd_does_not_say_not_run() {
    let p = Project::all_gcd("full");
    let v = p.survival();
    assert_eq!(v["survival_run"]["kind"], "full", "fixture: a full run");
    let s = v["survival"].as_str().unwrap_or_default();
    assert!(
        !s.contains("not run"),
        "274: the run happened, so the verdict does not say \"not run\": {s}"
    );
    assert!(
        s.contains("survival green"),
        "274: it says what it found: {s}"
    );
}

#[test]
fn f274_the_cached_run_after_it_does_not_say_not_run_either() {
    let p = Project::all_gcd("cached");
    p.survival();
    let v = p.survival();
    assert_eq!(
        v["survival_run"]["kind"], "cached",
        "fixture: nothing changed, the cache is served"
    );
    let s = v["survival"].as_str().unwrap_or_default();
    assert!(
        !s.contains("not run") && s.contains("survival green"),
        "274: a \"cached\" run serves the verdict it cached, never \"not run\": {s}"
    );
    let h = v["headline"].as_str().unwrap_or_default();
    assert!(!h.contains("not run"), "274: nor the headline: {h}");
}
