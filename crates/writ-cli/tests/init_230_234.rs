//! Sprint 11 (0.4.7) item 5: findings 230 and 234 and the signing key line.
//! Assertions written before the code (retro rule 1); failing tests are
//! `#[ignore]`d with the finding number until Amis lands item 5.
//!
//! Approved design (sprint 11 plan, "Items 4 and 5 design approved" and
//! "234 ruling", 2026-12-12):
//! - 230: `writ init -y` writes the Claude Code and Codex files whether or
//!   not the tool is detected, so init prints per tool "Claude Code:
//!   detected (...)" or "Claude Code: not detected (...)", then a line
//!   naming the files it writes and why: "because it is on by default;
//!   --no-claude skips it", or "because it was detected". Same shape for
//!   Codex and AGENTS.md. No dashes as punctuation in init output.
//! - 234: the slash command, SKILL.md, the workflow step in
//!   .writ/AGENT_INSTRUCTIONS.md and its command reference list carry one
//!   block for `--spec` and `--paths`, byte for byte, and it says what
//!   `writ seal` does (the guards below probe that).
//! - Key line: "signing keys generated for <identity> and for writ's
//!   convergence engine (.writ/keys)" when the run made them; nothing on a
//!   rerun that makes none.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

/// The approved 234 block, as text (backticks and line wrapping are the
/// surface's own; [`norm`] removes both before comparing).
const BLOCK: &str = "--spec <id>: optional when you hold exactly one claimed spec, or created \
                     exactly one unclaimed one; otherwise required, and writ names your specs \
                     when it refuses. --paths <files>: seals exactly these files. Without it, \
                     the seal takes the spec's own files, and files no open spec owns only when \
                     the spec declares no file scope and no other agent holds a claim.";
const BLOCK_END: &str = "no other agent holds a claim.";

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

/// Backticks out, every run of whitespace one space.
fn norm(s: &str) -> String {
    s.replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Project {
    /// A git repository with one commit and nothing of any agent tool.
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("writ-i230-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self { root };
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["config", "user.name", "fixture"]);
        p.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(p.root.join("README.md"), "base\n").unwrap();
        p.git(&["add", "-A"]);
        p.git(&["commit", "-q", "-m", "base"]);
        p
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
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

    /// `agent` None: a person at a shell.
    fn writ(&self, agent: Option<&str>, args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_writ"));
        c.args(args)
            .current_dir(&self.root)
            .env_remove("WRIT_AGENT_ID")
            .env_remove("WRIT_FORMAT")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("WRIT_AGENT_ID", a);
        }
        c.output().unwrap()
    }

    fn init(&self) -> String {
        let out = self.writ(None, &["init", "-y"]);
        assert!(out.status.success(), "init -y: {}", text(&out));
        text(&out)
    }

    fn ok(&self, agent: &str, args: &[&str]) -> String {
        let out = self.writ(Some(agent), args);
        assert!(
            out.status.success(),
            "writ {args:?} as {agent}:\n{}",
            text(&out)
        );
        text(&out)
    }
}

/// The first line of `out` that starts (after indentation and a marker)
/// with `label`.
fn line_with<'a>(out: &'a str, label: &str) -> Option<&'a str> {
    out.lines().find(|l| l.contains(label))
}

/// The per tool pair of lines: detection, then what it writes and why.
fn assert_tool(out: &str, tool: &str, detected: bool, files: &[&str], skip_flag: &str) {
    let want = if detected {
        format!("{tool}: detected")
    } else {
        format!("{tool}: not detected")
    };
    let det = line_with(out, &format!("{tool}: "))
        .unwrap_or_else(|| panic!("230: no '{tool}: ' detection line:\n{out}"));
    assert!(
        det.contains(&want),
        "230: {tool} says {want:?}: {det}\n{out}"
    );
    let writing = out
        .lines()
        .find(|l| l.contains("writing") && files.iter().all(|f| l.contains(f)))
        .unwrap_or_else(|| panic!("230: no line naming the {tool} files {files:?}:\n{out}"));
    let why = if detected {
        "because it was detected".to_string()
    } else {
        format!("because it is on by default; {skip_flag} skips it")
    };
    assert!(
        writing.contains(&why),
        "230: the {tool} line says why: {why:?}: {writing}"
    );
}

/// No dash used as punctuation: no em dash, no en dash, no " - ".
fn assert_no_dashes(out: &str, what: &str) {
    for (i, l) in out.lines().enumerate() {
        assert!(
            !l.contains('—') && !l.contains('–') && !l.contains(" - "),
            "230: {what} line {} uses a dash as punctuation: {l:?}",
            i + 1
        );
    }
}

const CLAUDE_FILES: [&str; 2] = ["CLAUDE.md", ".claude/settings.json"];
const CODEX_FILES: [&str; 1] = ["AGENTS.md"];

// ── 230 ────────────────────────────────────────────────────────────────

#[test]
#[ignore = "finding 230: init does not say what it detected or why it writes each tool's files (0.4.7 item 5, Amis)"]
fn f230_init_on_an_empty_repo_says_not_detected_and_writes_by_default() {
    let p = Project::new("empty");
    let out = p.init();
    assert_tool(&out, "Claude Code", false, &CLAUDE_FILES, "--no-claude");
    assert_tool(&out, "Codex", false, &CODEX_FILES, "--no-codex");
    // Behaviour unchanged: the files are written.
    for f in ["CLAUDE.md", ".claude/settings.json", "AGENTS.md"] {
        assert!(p.path(f).exists(), "{f} written");
    }
}

#[test]
#[ignore = "finding 230: init does not say what it detected or why it writes each tool's files (0.4.7 item 5, Amis)"]
fn f230_init_with_claude_present_says_detected_and_why() {
    let p = Project::new("claude");
    fs::create_dir_all(p.path(".claude")).unwrap();
    fs::write(p.path(".claude/settings.json"), "{}\n").unwrap();
    let out = p.init();
    assert_tool(&out, "Claude Code", true, &CLAUDE_FILES, "--no-claude");
    assert_tool(&out, "Codex", false, &CODEX_FILES, "--no-codex");
}

#[test]
#[ignore = "finding 230: init output uses dashes as punctuation (0.4.7 item 5, Amis)"]
fn f230_init_output_has_no_dashes_as_punctuation() {
    let empty = Project::new("dash-empty");
    assert_no_dashes(&empty.init(), "init on an empty repo");
    let claude = Project::new("dash-claude");
    fs::create_dir_all(claude.path(".claude")).unwrap();
    assert_no_dashes(&claude.init(), "init with .claude/ present");
}

// ── Key line ───────────────────────────────────────────────────────────

#[test]
#[ignore = "item 5 key line: init does not say it generated signing keys (0.4.7 item 5, Amis)"]
fn f_keyline_init_names_the_keys_it_made_and_a_rerun_says_nothing() {
    let p = Project::new("keys");
    let out = p.init();
    let tail = "and for writ's convergence engine (.writ/keys)";
    let lines: Vec<&str> = out
        .lines()
        .filter(|l| l.contains("signing keys generated for "))
        .collect();
    assert_eq!(lines.len(), 1, "key line: exactly one:\n{out}");
    let line = lines[0];
    assert!(line.contains(tail), "key line: {line}");
    let who = line
        .split("signing keys generated for ")
        .nth(1)
        .and_then(|r| r.split(" and for ").next())
        .unwrap_or_default()
        .trim();
    assert!(!who.is_empty(), "key line names an identity: {line}");
    assert!(
        p.path(&format!(".writ/keys/{who}.pub")).exists(),
        "key line: the named identity's key is in .writ/keys: {who}"
    );
    assert!(
        p.path(".writ/keys/convergence.pub").exists(),
        "the convergence key is in .writ/keys"
    );
    let again = p.init();
    assert!(
        !again.contains("signing keys generated"),
        "key line: a rerun that makes no key says nothing:\n{again}"
    );
}

// ── 234 ────────────────────────────────────────────────────────────────

/// The four surfaces the block lives on.
fn surfaces(p: &Project) -> Vec<(&'static str, String)> {
    let instructions = p.read(".writ/AGENT_INSTRUCTIONS.md");
    // The workflow step and the command reference list are both in
    // AGENT_INSTRUCTIONS.md; split it so each is checked on its own.
    let refs_at = instructions
        .find("## Commands")
        .or_else(|| instructions.find("Commands"))
        .unwrap_or(instructions.len());
    let (workflow, reference) = instructions.split_at(refs_at);
    vec![
        (
            ".claude/commands/writ-seal.md",
            p.read(".claude/commands/writ-seal.md"),
        ),
        (
            ".claude/skills/writ-seal/SKILL.md",
            p.read(".claude/skills/writ-seal/SKILL.md"),
        ),
        ("AGENT_INSTRUCTIONS.md workflow", workflow.to_string()),
        ("AGENT_INSTRUCTIONS.md reference", reference.to_string()),
    ]
}

/// The block as the surface writes it: from `--spec <id>` (with a leading
/// backtick when there is one) to the end of the block's last sentence.
fn raw_block(s: &str) -> Option<&str> {
    let mut start = s.find("--spec <id>")?;
    if s[..start].ends_with('`') {
        start -= 1;
    }
    let end = s[start..].find(BLOCK_END)? + start + BLOCK_END.len();
    Some(&s[start..end])
}

#[test]
#[ignore = "finding 234: the seal option text differs across the slash command, skill and instructions (0.4.7 item 5, Amis)"]
fn f234_the_seal_option_block_is_the_same_on_all_four_surfaces() {
    let p = Project::new("block");
    p.init();
    let mut blocks = Vec::new();
    for (name, body) in surfaces(&p) {
        assert!(
            norm(&body).contains(&norm(BLOCK)),
            "234: {name} carries the approved block:\n{body}"
        );
        blocks.push((
            name,
            raw_block(&body)
                .unwrap_or_else(|| panic!("234: {name}: block not found"))
                .to_string(),
        ));
    }
    for (name, b) in &blocks[1..] {
        assert_eq!(
            b, &blocks[0].1,
            "234: {name} differs byte for byte from {}",
            blocks[0].0
        );
    }
}

#[test]
#[ignore = "finding 234: the slash command says '--paths (default: all changes)' (0.4.7 item 5, Amis)"]
fn f234_no_surface_says_all_changes_or_auto_scoped_for_seal() {
    let p = Project::new("wrong");
    p.init();
    for (name, body) in surfaces(&p) {
        assert!(
            !body.contains("default: all changes"),
            "234: {name} says 'default: all changes':\n{body}"
        );
        // AGENT_INSTRUCTIONS.md also says "(auto-scoped to your spec)" on
        // the `writ spec done` line, which is a different claim (the spec
        // done closes); only seal lines are held to it.
        for l in body.lines().filter(|l| l.contains("writ seal")) {
            assert!(
                !l.contains("(auto-scoped to your spec)"),
                "234: {name} seal line says '(auto-scoped to your spec)': {l}"
            );
        }
    }
}

/// Guard (passes on 5523ad2): the `--spec` half of the block is what seal
/// does. One claimed spec: no `--spec` needed. Two: refused, naming both.
/// One unclaimed spec this identity created: seal claims it.
#[test]
fn g234_seal_spec_rule_matches_the_block() {
    let one = Project::new("one");
    one.writ(None, &["init", "-y", "--bare"]);
    one.ok(
        "a",
        &["spec", "add", "--id", "s1", "--title", "s1", "--claim"],
    );
    fs::write(one.path("x.txt"), "x\n").unwrap();
    let out = one.writ(
        Some("a"),
        &["seal", "-s", "w", "--agent", "a", "--paths", "x.txt"],
    );
    assert!(out.status.success(), "one claimed spec: {}", text(&out));
    assert!(text(&out).contains("spec: s1"), "{}", text(&out));

    let two = Project::new("two");
    two.writ(None, &["init", "-y", "--bare"]);
    for s in ["s1", "s2"] {
        two.ok("a", &["spec", "add", "--id", s, "--title", s, "--claim"]);
    }
    fs::write(two.path("x.txt"), "x\n").unwrap();
    let out = two.writ(
        Some("a"),
        &["seal", "-s", "w", "--agent", "a", "--paths", "x.txt"],
    );
    let t = text(&out);
    assert!(!out.status.success(), "two claimed specs refuse: {t}");
    assert!(t.contains("s1") && t.contains("s2"), "names both: {t}");

    let created = Project::new("created");
    created.writ(None, &["init", "-y", "--bare"]);
    created.ok("a", &["spec", "add", "--id", "s1", "--title", "s1"]);
    fs::write(created.path("x.txt"), "x\n").unwrap();
    let out = created.writ(
        Some("a"),
        &["seal", "-s", "w", "--agent", "a", "--paths", "x.txt"],
    );
    assert!(
        out.status.success() && text(&out).contains("spec: s1"),
        "one unclaimed spec it created: {}",
        text(&out)
    );
}

fn sealed_paths(out: &str) -> Vec<String> {
    out.lines()
        .map(str::trim)
        .filter(|l| l.starts_with("+ ") || l.starts_with("~ "))
        .map(|l| l[2..].trim().to_string())
        .collect()
}

/// Guard (passes on 5523ad2): the `--paths` half. Without `--paths` the
/// seal takes the spec's own files, and an unowned file only when the spec
/// declares no scope and no other agent holds a claim.
#[test]
fn g234_seal_scope_without_paths_matches_the_block() {
    let seal = |p: &Project| {
        text(&p.writ(
            Some("a"),
            &["seal", "-s", "w", "--agent", "a", "--spec", "s1"],
        ))
    };
    let setup = |tag: &str, scope: Option<&str>| {
        let p = Project::new(tag);
        p.writ(None, &["init", "-y", "--bare"]);
        let mut args = vec!["spec", "add", "--id", "s1", "--title", "s1", "--claim"];
        if let Some(s) = scope {
            args.extend_from_slice(&["--scope", s]);
        }
        p.ok("a", &args);
        p
    };
    // No scope, no other claim: the unowned file is sealed.
    let p = setup("noscope", None);
    fs::write(p.path("x.txt"), "x\n").unwrap();
    // (init's own .gitignore edit is pending and unowned too, so it is
    // sealed by the same rule.)
    let sealed = sealed_paths(&seal(&p));
    assert!(sealed.iter().any(|x| x == "x.txt"), "{sealed:?}");
    // Another agent holds a claim: left out.
    let p = setup("other", None);
    p.ok(
        "b",
        &["spec", "add", "--id", "s2", "--title", "s2", "--claim"],
    );
    fs::write(p.path("x.txt"), "x\n").unwrap();
    let out = seal(&p);
    assert!(sealed_paths(&out).is_empty(), "{out}");
    assert!(
        out.contains("x.txt") && out.contains("another agent holds an open claim"),
        "{out}"
    );
    // A declared scope: only the spec's own file.
    let p = setup("scoped", Some("a.txt"));
    fs::write(p.path("x.txt"), "x\n").unwrap();
    fs::write(p.path("a.txt"), "a\n").unwrap();
    assert_eq!(sealed_paths(&seal(&p)), ["a.txt"]);
}
