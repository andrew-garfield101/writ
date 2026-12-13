//! Finding 236 i and iii (0.4.7 item 7). Assertions written before the code
//! (retro rule 1); failing tests are `#[ignore]`d with 236.
//!
//! 236 i (ruling, sprint 10 log): `writ status` at a tty is for a person:
//! the human format when stdout is a tty and no format is configured; TOON
//! when piped or configured. Decision rule: `writ status` in a terminal
//! shows the same first screen as `writ context --format human`; `writ
//! status | cat` is unchanged.
//!
//! Readings (Bri, for CC):
//! - "Configured" follows `writ context`'s own tty rule (main.rs: no
//!   explicit `--format` and stdout a terminal gives human): an explicit
//!   `--format` or `WRIT_FORMAT` wins at a tty. `writ init` writes
//!   `[output] format = "toon"` into every project's config.toml, so if the
//!   project config counted as configured, `writ status` at a tty would stay
//!   TOON on every initialized repository and the fix would never show.
//! - "The same first screen as `writ context --format human`": the tty
//!   output is accepted if its first screen equals either `writ context
//!   --format human` or `writ status --format human` (header line, colour
//!   codes and blank lines aside). CC rules which; the test then narrows.
//!
//! 236 iii (checked on da3afd7, real): after `writ spec done`, `writ log`
//! prints "status:  InProgress" for the spec's seal while `writ status`
//! shows the spec complete. Ruling: the log line shows the current status
//! or says it is the status at seal time; either passes here.
//!
//! The tty is made with `script(1)` (`script -q /dev/null cmd` on macOS,
//! `script -qec cmd /dev/null` on Linux); no crate needed. Windows: skipped.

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

/// Terminal output as text: colour codes, carriage returns and script's
/// own EOF echo ("^D", the EOT byte and backspaces) removed.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for d in chars.by_ref() {
                        if d.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
            }
            '\r' | '\u{4}' | '\u{8}' => {}
            _ => out.push(c),
        }
    }
    // script(1) echoes the EOF it sends as the two characters "^D".
    out.replace("^D", "")
}

/// The first screen: the first 12 non-blank lines after the header line.
fn first_screen(s: &str) -> Vec<String> {
    plain(s)
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .skip(1)
        .take(12)
        .map(str::to_string)
        .collect()
}

fn is_toon_status(s: &str) -> bool {
    let p = plain(s);
    p.lines()
        .any(|l| l.starts_with("# writ status |") && l.contains("format: toon"))
        && p.lines().any(|l| l.starts_with("project_name:"))
}

impl Project {
    /// A repository with one spec, sealed and done (the S1 shape).
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-t236-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join("app.py"), "print('hi')\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p.ok(None, &["init", "-y", "--bare"]);
        let a = Some("alpha");
        p.ok(
            a,
            &[
                "spec",
                "add",
                "--id",
                "s1",
                "--title",
                "add health",
                "--claim",
            ],
        );
        fs::write(p.root.join("app.py"), "print('hi')\nprint('health')\n").unwrap();
        p.ok(
            a,
            &[
                "seal",
                "-s",
                "health route",
                "--agent",
                "alpha",
                "--spec",
                "s1",
                "--paths",
                "app.py",
            ],
        );
        p.ok(a, &["spec", "done", "s1", "--agent", "alpha", "--no-seal"]);
        p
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

    fn base_cmd(&self, program: &str, agent: Option<&str>) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.root)
            .env_remove("WRIT_AGENT_ID")
            .env_remove("WRIT_FORMAT")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("WRIT_AGENT_ID", a);
        }
        c
    }

    /// A person's writ command with stdout a pipe.
    fn writ(&self, agent: Option<&str>, args: &[&str]) -> Output {
        self.base_cmd(env!("CARGO_BIN_EXE_writ"), agent)
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, agent: Option<&str>, args: &[&str]) -> String {
        let out = self.writ(agent, args);
        assert!(out.status.success(), "writ {args:?}:\n{}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// A person's writ command with stdout a terminal (script(1)), with
    /// extra environment. Returns what the terminal showed.
    fn writ_tty(&self, args: &[&str], env: &[(&str, &str)]) -> String {
        let bin = env!("CARGO_BIN_EXE_writ");
        let mut c = self.base_cmd("script", None);
        if cfg!(target_os = "macos") {
            c.args(["-q", "/dev/null", bin]).args(args);
        } else {
            let line = std::iter::once(bin)
                .chain(args.iter().copied())
                .map(|a| format!("'{a}'"))
                .collect::<Vec<_>>()
                .join(" ");
            c.args(["-qec", &line, "/dev/null"]);
        }
        for (k, v) in env {
            c.env(k, v);
        }
        let out = c.output().expect("script(1) for a tty");
        assert!(out.status.success(), "tty writ {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

// ── 236 i ──────────────────────────────────────────────────────────────

#[cfg(unix)]
#[test]
#[ignore = "finding 236 i: writ status prints TOON to a person at a tty (0.4.7 item 7, Amis)"]
fn f236_status_at_a_tty_prints_the_human_first_screen() {
    let p = Project::new("tty");
    let tty = p.writ_tty(&["status"], &[]);
    assert!(
        !is_toon_status(&tty),
        "236 i: writ status at a tty with no format flag is not TOON:\n{}",
        plain(&tty)
    );
    let shown = first_screen(&tty);
    let context = first_screen(&p.writ_tty(&["context", "--format", "human"], &[]));
    let status_human = first_screen(&p.writ_tty(&["status", "--format", "human"], &[]));
    assert!(
        shown == context || shown == status_human,
        "236 i: the first screen is the human one:\n--- tty status\n{}\n--- context --format human\n{}\n--- status --format human\n{}",
        shown.join("\n"),
        context.join("\n"),
        status_human.join("\n")
    );
}

/// Guard (passes on da3afd7): piped, `writ status` stays TOON.
#[test]
fn g236_status_piped_stays_toon() {
    let p = Project::new("pipe");
    let out = p.ok(None, &["status"]);
    assert!(is_toon_status(&out), "{out}");
}

/// Guard (passes on da3afd7): a format given at a tty wins, by flag or by
/// WRIT_FORMAT.
#[cfg(unix)]
#[test]
fn g236_a_format_given_at_a_tty_wins() {
    let p = Project::new("given");
    let flag = p.writ_tty(&["status", "--format", "toon"], &[]);
    assert!(is_toon_status(&flag), "--format toon:\n{}", plain(&flag));
    let env = p.writ_tty(&["status"], &[("WRIT_FORMAT", "json")]);
    let v: serde_json::Value = serde_json::from_str(plain(&env).trim())
        .unwrap_or_else(|e| panic!("WRIT_FORMAT=json at a tty is JSON ({e}):\n{}", plain(&env)));
    assert!(v.get("project_name").is_some(), "{v}");
}

// ── 236 iii ────────────────────────────────────────────────────────────

#[test]
#[ignore = "finding 236 iii: writ log shows a seal InProgress while its spec is complete (0.4.7 item 7, Amis)"]
fn f236_log_does_not_show_a_completed_specs_seal_as_in_progress_without_saying_when() {
    let p = Project::new("log");
    let log = p.ok(None, &["log"]);
    let block: Vec<&str> = log
        .split("\n\n")
        .find(|b| b.contains("spec:") && b.contains("s1"))
        .unwrap_or_else(|| panic!("fixture: s1's seal in the log:\n{log}"))
        .lines()
        .collect();
    let status = block
        .iter()
        .find(|l| l.trim_start().starts_with("status:"))
        .unwrap_or_else(|| panic!("fixture: a status line:\n{}", block.join("\n")));
    let low = status.to_lowercase();
    assert!(
        status.contains("Complete") || low.contains("at seal time") || low.contains("when sealed"),
        "236 iii: spec s1 is complete; the seal's log line shows the current status or says it is the status at seal time: {status:?}"
    );
}
