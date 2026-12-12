//! Finding 238 i (0.4.7 item 4): the finish doctor line shows a neutral
//! marker, not a cross, when fast checks are clean and survival is not yet
//! green (not run, or stale); the cross stays for red. Finding 112's rule
//! still holds: a check mark only when both tiers are green. Assertions
//! written before the code (retro rule 1), ignored with the finding number.
//!
//! Exit (sprint 11 plan): `finish --dry-run` on a clean repo with survival
//! not run prints no cross. 0.4.6 prints
//! "✗ doctor: fast checks clean; survival not run; run `writ doctor --survival`".

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

const CROSS: char = '✗';
const CHECK: char = '✓';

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
            std::env::temp_dir().join(format!("writ-m238-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join(".gitignore"), ".writ/\n").unwrap();
        fs::write(p.root.join("README.md"), "base\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok("human", &["init", "-y", "--bare"]);
        p
    }

    fn write(&self, rel: &str, content: &str) {
        fs::write(self.root.join(rel), content).unwrap();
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

    /// `agent` claims `spec`, seals `rel` as it is on disk.
    fn seal(&self, agent: &str, spec: &str, rel: &str) {
        self.ok(
            agent,
            &[
                "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", rel,
            ],
        );
    }

    fn claim(&self, agent: &str, spec: &str) {
        self.ok(
            agent,
            &["spec", "add", "--id", spec, "--title", spec, "--claim"],
        );
    }

    fn done(&self, agent: &str, spec: &str) {
        self.ok(
            agent,
            &["spec", "done", spec, "--agent", agent, "--no-seal"],
        );
    }

    /// The doctor line `writ finish --dry-run` prints.
    fn finish_doctor_line(&self) -> String {
        let out = self.writ("human", &["finish", "--dry-run"]);
        let all = text(&out);
        all.lines()
            .find(|l| l.contains("doctor:"))
            .unwrap_or_else(|| panic!("no doctor line in finish --dry-run:\n{all}"))
            .to_string()
    }
}

/// A clean repository: one done spec with one sealed file, nothing else.
fn clean(tag: &str) -> Project {
    let p = Project::new(tag);
    p.claim("alpha", "sa");
    p.write("a.txt", "a\n");
    p.seal("alpha", "sa", "a.txt");
    p.done("alpha", "sa");
    p
}

#[test]
#[ignore = "finding 238 i: finish prints a cross beside 'fast checks clean' when survival is not yet green (0.4.7 item 4, Amis)"]
fn f238_finish_doctor_line_has_no_cross_when_clean_and_survival_not_yet_green() {
    // Survival not run.
    let p = clean("notrun");
    let line = p.finish_doctor_line();
    assert!(
        line.contains("fast checks clean") && line.contains("survival not run"),
        "fixture: the not run state: {line}"
    );
    assert!(
        !line.contains(CROSS),
        "238 i: no cross when fast checks are clean and survival has not run: {line}"
    );
    assert!(
        !line.contains(CHECK),
        "112: no check mark until survival is green: {line}"
    );
    // Survival was green and the store changed since (stale): not yet green
    // either, so the same neutral marker.
    p.ok("human", &["doctor", "--survival"]);
    p.claim("bravo", "sb");
    p.write("b.txt", "b\n");
    p.seal("bravo", "sb", "b.txt");
    p.done("bravo", "sb");
    let stale = p.finish_doctor_line();
    assert!(
        stale.contains("fast checks clean") && stale.contains("changed since"),
        "fixture: the stale state: {stale}"
    );
    assert!(
        !stale.contains(CROSS) && !stale.contains(CHECK),
        "238 i: no cross and no check mark when survival is stale: {stale}"
    );
}

/// Guard: survival red (fast checks clean) keeps the cross on that line.
/// The shape of doctor_states.rs `survival_red_without_override_...`: b's
/// second seal from a stale buffer drops a line a sealed on b's tip, so the
/// merge finish would commit loses a sealed line. The fixture switch
/// `[seal] foreign_line_check = false` is on only while the seals land.
#[test]
fn g238_finish_doctor_line_keeps_the_cross_when_survival_is_red() {
    let p = Project::new("red");
    p.claim("human", "setup");
    p.write("shared.txt", &numbered(&[]));
    p.seal("human", "setup", "shared.txt");
    p.done("human", "setup");
    p.ok("human", &["finish", "-y", "--no-check"]);

    let cfg = p.root.join(".writ/config.toml");
    let before = fs::read_to_string(&cfg).unwrap();
    fs::write(
        &cfg,
        format!("{before}\n[seal]\nforeign_line_check = false\n"),
    )
    .unwrap();
    p.claim("a", "sa");
    p.claim("b", "sb");
    p.write("shared.txt", &numbered(&[(30, "B")]));
    p.seal("b", "sb", "shared.txt");
    p.write("shared.txt", &numbered(&[(5, "alpha-from-a"), (30, "B")]));
    p.seal("a", "sa", "shared.txt");
    p.write("shared.txt", &numbered(&[(30, "B2")]));
    p.seal("b", "sb", "shared.txt");
    p.done("a", "sa");
    p.done("b", "sb");
    fs::write(&cfg, before).unwrap();

    let surv = p.writ("human", &["doctor", "--survival"]);
    assert!(
        text(&surv).contains("survival red"),
        "fixture: survival red:\n{}",
        text(&surv)
    );
    let line = p.finish_doctor_line();
    assert!(
        line.contains("survival red") && line.contains(CROSS),
        "the cross stays for red: {line}"
    );
}
