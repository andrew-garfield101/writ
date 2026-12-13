//! Finding 233 (0.4.7 plan item 8): hooks do not pin an absolute binary
//! path. Assertions written before the code (retro rule 1); failing tests
//! are `#[ignore]`d with 233.
//!
//! Approved design and rulings (sprint 11 plan, "Item 8 plan approved" and
//! "Item 8 inputs (Djo)", 2026-12-13): every generated hook command is one
//! POSIX sh line from one template; it checks `WRIT_BIN` first when set,
//! then `command -v writ`, then in order /opt/homebrew/bin/writ,
//! /usr/local/bin/writ, /home/linuxbrew/.linuxbrew/bin/writ,
//! $HOME/.local/bin/writ, ${CARGO_HOME:-$HOME/.cargo}/bin/writ,
//! $HOME/Library/Python/3.*/bin/writ, and execs the first executable one;
//! with none found it exits 0 and prints one stderr line ("writ: not found
//! on PATH or in the known install locations; this edit was not sealed;
//! ..."). A rerun of init migrates the old `F='<path>'` commands; doctor
//! reads the new form as current and the old form as stale.
//!
//! The exit test is Djo's driver (scratchpad/djo233/x233.sh): settings.json
//! from `writ init` with writ at path A, then A removed and writ only at
//! path B ($HOME/.local/bin under a scratch HOME, PATH=/usr/bin:/bin), and
//! the PostToolUse hook must seal the first edit. It needs a seal with a
//! spec id, because the bridge import already seals a.py.
//!
//! This Mac has brew writ at /opt/homebrew/bin, which the resolver tries
//! before $HOME/.local/bin. The exit test and the "none found" test rewrite
//! the three fixed system locations in the command to absent paths, so they
//! do not depend on what is installed (the order of all six is asserted by
//! the shape test), and B is a wrapper that records its own run. Windows (Git Bash, `.exe` names) is not tested
//! here: there is no Windows machine for it, and the file is unix only.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::Value;

/// The install locations after PATH, in the ruled order, as the command
/// spells them.
const LOCATIONS: [&str; 6] = [
    "/opt/homebrew/bin/writ",
    "/usr/local/bin/writ",
    "/home/linuxbrew/.linuxbrew/bin/writ",
    "$HOME/.local/bin/writ",
    "${CARGO_HOME:-$HOME/.cargo}/bin/writ",
    "$HOME/Library/Python/3.*/bin/writ",
];
/// The fixed system locations a test rewrites to absent paths.
const SYSTEM_LOCATIONS: [&str; 3] = [
    "/opt/homebrew/bin/writ",
    "/usr/local/bin/writ",
    "/home/linuxbrew/.linuxbrew/bin/writ",
];
const SESSION: &str = "00000000-0000-4000-8000-0000000002ff";

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A scratch tree: `a/bin` (machine A's writ), `home` (machine B's HOME),
/// `proj` (the repository).
struct Machines {
    base: PathBuf,
}

impl Drop for Machines {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(&self.base);
        }
    }
}

impl Machines {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("writ-h233-{tag}-{}-{nanos}", std::process::id()));
        for d in ["a/bin", "home/.local/bin", "proj"] {
            fs::create_dir_all(base.join(d)).unwrap();
        }
        let m = Self { base };
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_writ"), m.a_writ()).unwrap();
        m.git(&["init", "-q", "-b", "main"]);
        fs::write(m.proj().join("a.py"), "def a():\n    return 1\n").unwrap();
        m.git(&["add", "-A"]);
        m.git(&[
            "-c",
            "user.name=ci",
            "-c",
            "user.email=ci@localhost",
            "commit",
            "-qm",
            "base",
        ]);
        m
    }

    fn proj(&self) -> PathBuf {
        self.base.join("proj")
    }
    fn home(&self) -> PathBuf {
        self.base.join("home")
    }
    fn a_writ(&self) -> PathBuf {
        self.base.join("a/bin/writ")
    }
    fn b_writ(&self) -> PathBuf {
        self.home().join(".local/bin/writ")
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.proj())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    }

    /// `env -i HOME=<home> PATH=<path>` plus `extra`, in the project.
    fn clean(&self, program: &Path, path: &str, extra: &[(&str, &str)]) -> Command {
        let mut c = Command::new(program);
        c.current_dir(self.proj())
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", path);
        for (k, v) in extra {
            c.env(k, v);
        }
        c
    }

    /// Machine A: `writ init -y` with writ at path A on PATH.
    fn init_on_a(&self) {
        let path = format!("{}:/usr/bin:/bin", self.base.join("a/bin").display());
        let out = self
            .clean(&self.a_writ(), &path, &[])
            .args(["init", "-y"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "init on A: {}", text(&out));
    }

    fn settings(&self) -> Value {
        serde_json::from_str(
            &fs::read_to_string(self.proj().join(".claude/settings.json")).unwrap(),
        )
        .unwrap()
    }

    fn set_settings(&self, v: &Value) {
        fs::write(
            self.proj().join(".claude/settings.json"),
            serde_json::to_string_pretty(v).unwrap(),
        )
        .unwrap();
    }

    /// Every writ hook command, with its event.
    fn commands(&self) -> Vec<(String, String)> {
        let s = self.settings();
        let mut out = vec![];
        for (ev, entries) in s["hooks"].as_object().unwrap() {
            for e in entries.as_array().into_iter().flatten() {
                for h in e["hooks"].as_array().into_iter().flatten() {
                    if let Some(c) = h["command"].as_str().filter(|c| c.contains("writ")) {
                        out.push((ev.clone(), c.to_string()));
                    }
                }
            }
        }
        out
    }

    fn post_tool_use(&self) -> String {
        self.commands()
            .into_iter()
            .find(|(ev, _)| ev == "PostToolUse")
            .expect("a PostToolUse writ hook")
            .1
    }

    /// The edit's PostToolUse stdin (the Claude Code fixture, pointed here).
    fn edit_json(&self) -> String {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude_hooks/post_tool_use_edit_main.json");
        let mut v: Value = serde_json::from_str(&fs::read_to_string(fixture).unwrap()).unwrap();
        let root = self.proj().display().to_string();
        v["cwd"] = Value::from(root.clone());
        v["session_id"] = Value::from(SESSION);
        let file = format!("{root}/a.py");
        v["tool_input"]["file_path"] = Value::from(file.clone());
        v["tool_response"]["filePath"] = Value::from(file);
        v.to_string()
    }

    /// Run `command` as the hook runner does, with `path` and `extra`.
    fn run_hook(&self, command: &str, path: &str, extra: &[(&str, &str)]) -> Output {
        use std::io::Write;
        let mut env = vec![("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", SESSION)];
        env.extend_from_slice(extra);
        let mut child = self
            .clean(Path::new("/bin/sh"), path, &env)
            .args(["-c", command])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(self.edit_json().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// Seals with a spec id that record a.py, read with the real binary.
    fn spec_seals_of_a(&self) -> usize {
        let out = self
            .clean(Path::new(env!("CARGO_BIN_EXE_writ")), "/usr/bin:/bin", &[])
            .args(["log", "--all", "--format", "json"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        v.as_array()
            .into_iter()
            .flatten()
            .filter(|s| !s["spec_id"].is_null())
            .filter(|s| {
                s["changes"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|x| x["path"] == "a.py"))
            })
            .count()
    }

    /// An executable wrapper at `at` that appends `tag` to `<home>/ran` and
    /// then runs the real writ (or exits 0 when `real` is false).
    fn wrapper(&self, at: &Path, tag: &str, real: bool) {
        let tail = if real {
            format!("exec '{}' \"$@\"", env!("CARGO_BIN_EXE_writ"))
        } else {
            "exit 0".to_string()
        };
        let ran = self.home().join("ran");
        fs::write(
            at,
            format!("#!/bin/sh\necho {tag} >> '{}'\n{tail}\n", ran.display()),
        )
        .unwrap();
        fs::set_permissions(at, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn ran(&self) -> String {
        fs::read_to_string(self.home().join("ran")).unwrap_or_default()
    }
}

/// The old pinned form 0.4.6 writes, with a path that is gone.
fn old_form() -> String {
    "F='/nonexistent/old-machine/writ'; W=$(command -v writ 2>/dev/null) || W=\"$F\"; \
     \"$W\" hook 2>/dev/null || true"
        .to_string()
}

// ── (a) the exit test ──────────────────────────────────────────────────

#[test]
#[ignore = "finding 233: hooks pin writ init's absolute path (0.4.7 item 8, Amis)"]
fn f233_settings_from_path_a_seal_the_first_edit_with_writ_only_at_path_b() {
    let m = Machines::new("exit");
    m.init_on_a();
    fs::remove_file(m.a_writ()).unwrap(); // machine A's writ is not on machine B
    m.wrapper(&m.b_writ(), "B", true);
    fs::write(m.proj().join("a.py"), "def a():\n    return 2\n").unwrap();
    // The fixed system locations are rewritten to absent paths so the run
    // is the same on any machine (this Mac has brew writ at
    // /opt/homebrew/bin, which the resolver tries first); their order is
    // asserted by the shape test.
    let mut cmd = m.post_tool_use();
    for l in SYSTEM_LOCATIONS {
        cmd = cmd.replace(l, "/nonexistent/233/writ");
    }
    let out = m.run_hook(&cmd, "/usr/bin:/bin", &[]);
    assert!(
        m.spec_seals_of_a() >= 1,
        "233: the first edit is sealed with writ only at B; hook output {:?}; command: {}",
        text(&out),
        &cmd[..cmd.len().min(160)]
    );
    assert!(
        m.ran().contains('B'),
        "233: the hook ran writ at B ($HOME/.local/bin)"
    );
}

// ── (b) one resolver line, in the ruled order ──────────────────────────

#[test]
#[ignore = "finding 233: hook commands are not the resolver line (0.4.7 item 8, Amis)"]
fn f233_every_hook_command_is_one_resolver_line_in_the_ruled_order() {
    let m = Machines::new("shape");
    m.init_on_a();
    let a = m.a_writ().display().to_string();
    let cmds = m.commands();
    assert!(cmds.len() >= 7, "fixture: init wrote the hooks: {cmds:?}");
    for (ev, c) in &cmds {
        assert!(!c.contains('\n'), "233: {ev}: one line: {c}");
        assert!(
            !c.contains(&a) && !c.contains("F='"),
            "233: {ev}: no pinned path: {c}"
        );
        let at = |needle: &str| {
            c.find(needle)
                .unwrap_or_else(|| panic!("233: {ev}: the command names {needle:?}: {c}"))
        };
        let mut order = vec![at("WRIT_BIN"), at("command -v writ")];
        order.extend(LOCATIONS.iter().map(|l| at(l)));
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "233: {ev}: WRIT_BIN, then PATH, then the locations in order: {c}"
        );
    }
}

#[test]
#[ignore = "finding 233: with no writ found the hook is silent (0.4.7 item 8, Amis)"]
fn f233_with_no_writ_found_the_hook_exits_0_with_one_stderr_line() {
    let m = Machines::new("none");
    m.init_on_a();
    fs::remove_file(m.a_writ()).unwrap();
    let mut cmd = m.post_tool_use();
    for l in SYSTEM_LOCATIONS {
        cmd = cmd.replace(l, "/nonexistent/233/writ");
    }
    let out = m.run_hook(&cmd, "/usr/bin:/bin", &[]);
    assert_eq!(out.status.code(), Some(0), "233: exit 0: {}", text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        1,
        "233: one stderr line when no writ is found: {err:?}"
    );
    assert!(
        lines[0].contains("not found") && lines[0].contains("not sealed"),
        "233: it says writ was not found and the edit was not sealed: {}",
        lines[0]
    );
}

// ── (c) WRIT_BIN wins ──────────────────────────────────────────────────

#[test]
#[ignore = "finding 233: the hook does not read WRIT_BIN (0.4.7 item 8, Amis)"]
fn f233_writ_bin_wins_over_a_writ_on_path() {
    let m = Machines::new("writbin");
    m.init_on_a();
    let path_dir = m.base.join("path/bin");
    fs::create_dir_all(&path_dir).unwrap();
    m.wrapper(&path_dir.join("writ"), "PATH", false);
    let chosen = m.base.join("chosen-writ");
    m.wrapper(&chosen, "WRIT_BIN", true);
    let path = format!("{}:/usr/bin:/bin", path_dir.display());
    let chosen_s = chosen.display().to_string();
    let out = m.run_hook(&m.post_tool_use(), &path, &[("WRIT_BIN", &chosen_s)]);
    assert!(
        m.ran().contains("WRIT_BIN") && !m.ran().contains("PATH"),
        "233: WRIT_BIN runs, not the writ on PATH: ran {:?}; {}",
        m.ran(),
        text(&out)
    );
}

// ── (d) doctor reads the new form as current, the old as stale ─────────

#[test]
#[ignore = "finding 233: init does not write the resolver form (0.4.7 item 8, Amis)"]
fn f233_doctor_reads_the_resolver_form_as_current() {
    let m = Machines::new("doctor-new");
    m.init_on_a();
    assert!(
        m.commands().iter().all(|(_, c)| c.contains("WRIT_BIN")),
        "233: init wrote the resolver form: {:?}",
        m.commands()
    );
    // Machine B: A is gone, writ is at B; doctor run by B.
    fs::remove_file(m.a_writ()).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_writ"), m.b_writ()).unwrap();
    let out = m
        .clean(&m.b_writ(), "/usr/bin:/bin", &[])
        .args(["doctor", "--format", "json"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let stale: Vec<&Value> = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| {
            f["check"] == "version_skew"
                && f["paths"]
                    .as_array()
                    .is_some_and(|p| p.iter().any(|x| x == ".claude/settings.json"))
        })
        .collect();
    assert!(
        stale.is_empty(),
        "233: the resolver form is not a stale hook: {stale:?}"
    );
}

/// Guard (passes on da3afd7): the old pinned form with a path that is gone
/// reads as stale (version_skew on .claude/settings.json, fix `writ init -y`).
#[test]
fn g233_the_old_pinned_form_still_reads_as_stale() {
    let m = Machines::new("doctor-old");
    m.init_on_a();
    let mut s = m.settings();
    for (_, entries) in s["hooks"].as_object_mut().unwrap() {
        for e in entries.as_array_mut().unwrap() {
            for h in e["hooks"].as_array_mut().unwrap() {
                if h["command"].as_str().is_some_and(|c| c.contains("hook")) {
                    h["command"] = Value::from(old_form());
                }
            }
        }
    }
    m.set_settings(&s);
    let out = m
        .clean(&m.a_writ(), "/usr/bin:/bin", &[])
        .args(["doctor", "--format", "json"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        v["findings"].as_array().into_iter().flatten().any(|f| {
            f["check"] == "version_skew"
                && f["fix_command"] == "writ init -y"
                && f["paths"]
                    .as_array()
                    .is_some_and(|p| p.iter().any(|x| x == ".claude/settings.json"))
        }),
        "the old form with a gone path is version_skew: {v:#}"
    );
}

// ── (e) a rerun of init migrates the old form ──────────────────────────

#[test]
#[ignore = "finding 233: a rerun of init writes a pinned path again (0.4.7 item 8, Amis)"]
fn f233_a_rerun_of_init_rewrites_an_old_pinned_command_to_the_resolver() {
    let m = Machines::new("rerun");
    m.init_on_a();
    let mut s = m.settings();
    for (_, entries) in s["hooks"].as_object_mut().unwrap() {
        for e in entries.as_array_mut().unwrap() {
            for h in e["hooks"].as_array_mut().unwrap() {
                if h["command"].as_str().is_some_and(|c| c.contains("hook")) {
                    h["command"] = Value::from(old_form());
                }
            }
        }
    }
    m.set_settings(&s);
    m.init_on_a();
    for (ev, c) in m.commands() {
        assert!(
            c.contains("WRIT_BIN") && !c.contains("F='"),
            "233: {ev}: the rerun wrote the resolver form: {c}"
        );
    }
}
