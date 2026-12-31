//! Findings 301 and 302 (sprint 12, from Bri's fold review at ca027af,
//! evidence/0.4.8-fold-ux/): `writ status` printed git worktrees as
//! workspaces named `wt-wt-<id>`, kept them "ready to converge" after a
//! finish committed them, and advised `writ converge-all`. Assertions written
//! before the code (retro rule 1); failing tests are `#[ignore]`d with
//! "301/302".
//!
//! Ruling (CC 2026-12-28, strings agreed with Amis): status shows git
//! worktrees in their own "Worktrees" block, never as workspaces and never
//! with converge-all advice. Each line names the worktree id once, its
//! directory (relative to the main checkout), its branch, its sealed path
//! count and its fold state:
//! - "ready: N done spec(s)" (done, uncommitted specs no finish has folded);
//! - "committed in <short sha>" (the commit that folded it);
//! - "skipped: <reason>" (the word from the last finish's skip record:
//!   conflict, live claim, unsealed changes, would lose lines, no base, not
//!   a worktree of this checkout);
//! - "nothing new";
//! - "gone: folds at the next finish" (a removed worktree, listed only while
//!   it has done uncommitted specs).
//!
//! `--format json` carries a `worktrees` array, always present (`[]` when
//! none): items `{id, path, branch, sealed_paths, state: {kind, commit?,
//! reason?, done_specs?}}`, kind one of ready, committed, skipped,
//! nothing_new, gone. The human block is absent when there are none.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::Value;

fn numbered(prefix: &str, edits: &[(usize, &str)]) -> String {
    (1..=10)
        .map(|i| match edits.iter().find(|(k, _)| *k == i) {
            Some((_, s)) => format!("{s}\n"),
            None => format!("{prefix} {i}\n"),
        })
        .collect()
}

struct Project {
    base: PathBuf,
    main: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(&self.base);
        }
    }
}

impl Project {
    fn new(tag: &str) -> Self {
        Self::new_with(tag, true)
    }

    /// `commit_generated` false: `writ init -y` ran but its generated files
    /// (.claude/settings.json and the rest) stay uncommitted, as init leaves
    /// them (finding 320's fixture).
    fn new_with(tag: &str, commit_generated: bool) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let raw =
            std::env::temp_dir().join(format!("writ-stwt-{tag}-{}-{nanos}", std::process::id()));
        for d in ["main", "home", "bin"] {
            fs::create_dir_all(raw.join(d)).unwrap();
        }
        let base = raw.canonicalize().unwrap();
        let p = Self {
            main: base.join("main"),
            home: base.join("home"),
            bin: base.join("bin"),
            base,
        };
        #[cfg(unix)]
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_writ"), p.bin.join("writ")).unwrap();
        p.git(&p.main, &["init", "-q", "-b", "main"]);
        p.git(&p.main, &["config", "user.name", "fixture"]);
        p.git(
            &p.main,
            &["config", "user.email", "fixture@example.invalid"],
        );
        for (f, pre) in [("a.txt", "a"), ("b.txt", "b"), ("c.txt", "c")] {
            write(&p.main.join(f), &numbered(pre, &[]));
        }
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "-m", "base"]);
        p.ok(&p.main, None, &["init", "-y"]);
        if commit_generated {
            p.git(&p.main, &["add", "-A"]);
            p.git(&p.main, &["commit", "-q", "--no-verify", "-m", "writ init"]);
        }
        p
    }

    fn sibling(&self, id: &str) -> PathBuf {
        self.git(
            &self.main,
            &["worktree", "add", "-q", "-b", id, &format!("../{id}")],
        );
        self.base.join(id)
    }

    fn claude_layout(&self, id: &str) -> PathBuf {
        let rel = format!(".claude/worktrees/{id}");
        self.git(
            &self.main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &format!("worktree-{id}"),
                &rel,
                "HEAD",
            ],
        );
        self.main.join(rel)
    }

    fn cmd(&self, program: &str, cwd: &Path, agent: Option<&str>) -> Command {
        let mut c = Command::new(program);
        c.current_dir(cwd)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", self.bin.display()),
            )
            .env("HOME", &self.home)
            .env("TMPDIR", std::env::temp_dir())
            .env("WRIT_EXCLUDES_FILE", self.home.join("no-global-excludes"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("WRIT_AGENT_ID", a);
        }
        c
    }

    fn writ(&self, cwd: &Path, agent: Option<&str>, args: &[&str]) -> Output {
        self.cmd(self.bin.join("writ").to_str().unwrap(), cwd, agent)
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, cwd: &Path, agent: Option<&str>, args: &[&str]) -> String {
        let out = self.writ(cwd, agent, args);
        assert!(
            out.status.success(),
            "writ {args:?} in {} as {agent:?} failed ({:?}):\n{}",
            cwd.display(),
            out.status.code(),
            text(&out)
        );
        text(&out)
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.cmd("git", cwd, None).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// In `cwd`, `agent` opens `spec`, writes and seals `rel`, marks it done.
    fn sealed_and_done(&self, cwd: &Path, agent: &str, spec: &str, rel: &str, content: &str) {
        self.ok(
            cwd,
            Some(agent),
            &["spec", "add", "--id", spec, "--title", spec, "--claim"],
        );
        write(&cwd.join(rel), content);
        self.ok(
            cwd,
            Some(agent),
            &[
                "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", rel,
            ],
        );
        self.ok(
            cwd,
            Some(agent),
            &[
                "spec",
                "done",
                spec,
                "--agent",
                agent,
                "-s",
                "done",
                "--no-seal",
            ],
        );
    }

    fn human(&self) -> String {
        self.ok(&self.main, None, &["status", "--format", "human"])
    }

    fn json(&self) -> Value {
        let out = self.writ(&self.main, None, &["status", "--format", "json"]);
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("status --format json ({e}):\n{}", text(&out)))
    }

    fn finish(&self) -> Output {
        self.writ(&self.main, None, &["finish", "-y"])
    }

    fn head(&self) -> String {
        self.git(&self.main, &["rev-parse", "HEAD"])
            .trim()
            .to_string()
    }
}

fn write(p: &Path, s: &str) {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(p, s).unwrap();
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// The lines of the human "Worktrees" block (after its heading, until the
/// next "──" heading or the end).
fn worktree_block(human: &str) -> Option<Vec<String>> {
    let mut lines = human.lines();
    lines.find(|l| l.trim_start().starts_with("──") && l.contains("Worktrees"))?;
    Some(
        lines
            .take_while(|l| !l.trim_start().starts_with("──"))
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// The block line for worktree `id` (its first field is the id).
fn line_for(block: &[String], id: &str) -> Option<String> {
    block
        .iter()
        .find(|l| l.split_whitespace().next() == Some(id))
        .cloned()
}

/// The `worktrees` item for `id`.
fn item(v: &Value, id: &str) -> Option<Value> {
    v["worktrees"]
        .as_array()?
        .iter()
        .find(|w| w["id"] == id)
        .cloned()
}

/// Collects failures so one test reports every check.
#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    fn check(&mut self, ok: bool, msg: impl FnOnce() -> String) {
        if !ok {
            self.0.push(msg());
        }
    }
    fn assert_none(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n\n"));
    }
}

/// Every line names `id` once, its directory, `branch <b>` and the sealed
/// path count; the line ends with `state`.
fn check_line(
    f: &mut Failures,
    block: &[String],
    id: &str,
    dir: &str,
    branch: &str,
    sealed: usize,
    state: &str,
) {
    let Some(l) = line_for(block, id) else {
        f.check(false, || format!("a Worktrees line for {id}: {block:#?}"));
        return;
    };
    let count = format!("{sealed} sealed path");
    f.check(
        // Amis's rule (CC 2026-12-28): the first field is the id, and the
        // workspace name `wt-<id>` (the 301 doubling) never appears; the
        // directory and branch may carry the id themselves.
        l.split_whitespace().next() == Some(id)
            && !l.contains(&format!("wt-{id}"))
            && l.contains(dir)
            && l.contains(&format!("branch {branch}"))
            && l.contains(&count)
            && l.trim_end().ends_with(state),
        || format!("{id}: line starts with {id}, never wt-{id}, has {dir}, branch {branch}, {count}, ends {state:?}: {l:?}"),
    );
}

// ── The block, before any finish ───────────────────────────────────────

#[test]
fn status_lists_worktrees_in_their_own_block_ready_with_their_done_specs() {
    let p = Project::new("ready");
    let sib = p.sibling("wt-sib");
    let cc = p.claude_layout("cc");
    p.sealed_and_done(
        &sib,
        "sib",
        "ssib",
        "a.txt",
        &numbered("a", &[(2, "a 2 from wt-sib")]),
    );
    p.sealed_and_done(
        &cc,
        "cc",
        "scc",
        "b.txt",
        &numbered("b", &[(3, "b 3 from cc")]),
    );
    let human = p.human();
    let v = p.json();
    let mut f = Failures::default();
    match worktree_block(&human) {
        Some(block) => {
            check_line(
                &mut f,
                &block,
                "wt-sib",
                "../wt-sib",
                "wt-sib",
                1,
                "ready: 1 done spec(s)",
            );
            check_line(
                &mut f,
                &block,
                "cc",
                ".claude/worktrees/cc",
                "worktree-cc",
                1,
                "ready: 1 done spec(s)",
            );
        }
        None => f.check(false, || format!("a Worktrees block:\n{human}")),
    }
    for (id, path, branch) in [
        ("wt-sib", "../wt-sib", "wt-sib"),
        ("cc", ".claude/worktrees/cc", "worktree-cc"),
    ] {
        let w = item(&v, id).unwrap_or(Value::Null);
        f.check(
            w["path"] == path
                && w["branch"] == branch
                && w["sealed_paths"] == 1
                && w["state"]["kind"] == "ready"
                && w["state"]["done_specs"] == 1,
            || format!("json worktrees[{id}]: path {path}, branch {branch}, sealed_paths 1, state ready with done_specs 1: {w:#}"),
        );
    }
    f.assert_none();
}

#[test]
fn status_never_shows_a_worktree_as_a_workspace_or_advises_converge_all() {
    let p = Project::new("no-ws");
    let sib = p.sibling("wt-sib");
    let cc = p.claude_layout("cc");
    p.sealed_and_done(
        &sib,
        "sib",
        "ssib",
        "a.txt",
        &numbered("a", &[(2, "a 2 from wt-sib")]),
    );
    p.sealed_and_done(
        &cc,
        "cc",
        "scc",
        "b.txt",
        &numbered("b", &[(3, "b 3 from cc")]),
    );
    let human = p.human();
    let mut f = Failures::default();
    f.check(
        !human.contains("wt-wt-") && !human.contains("wt-cc"),
        || format!("no workspace names (wt-wt-sib, wt-cc) in human output:\n{human}"),
    );
    f.check(!human.contains("converge-all"), || {
        format!("no converge-all advice:\n{human}")
    });
    let ws: Vec<&str> = human
        .lines()
        .skip_while(|l| !(l.trim_start().starts_with("──") && l.contains("Workspaces")))
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with("──"))
        .collect();
    f.check(
        !ws.iter()
            .any(|l| l.contains("wt-sib") || l.contains("worktrees/cc")),
        || format!("no worktree under Workspaces: {ws:#?}"),
    );
    f.assert_none();
}

// ── After a finish ─────────────────────────────────────────────────────

#[test]
fn after_a_finish_a_committed_worktree_reads_committed_in_its_commit() {
    let p = Project::new("committed");
    let sib = p.sibling("wt-sib");
    p.sealed_and_done(
        &sib,
        "sib",
        "ssib",
        "a.txt",
        &numbered("a", &[(2, "a 2 from wt-sib")]),
    );
    let out = p.finish();
    assert!(
        out.status.success(),
        "fixture: finish commits the worktree:\n{}",
        text(&out)
    );
    let head = p.head();
    let human = p.human();
    let v = p.json();
    let mut f = Failures::default();
    f.check(!human.contains("ready to converge"), || {
        format!("nothing reads ready to converge after the commit:\n{human}")
    });
    match worktree_block(&human) {
        Some(block) => check_line(
            &mut f,
            &block,
            "wt-sib",
            "../wt-sib",
            "wt-sib",
            1,
            &format!("committed in {}", &head[..7]),
        ),
        None => f.check(false, || format!("a Worktrees block:\n{human}")),
    }
    let w = item(&v, "wt-sib").unwrap_or(Value::Null);
    f.check(
        w["state"]["kind"] == "committed" && w["state"]["commit"] == head.as_str(),
        || format!("json state committed with commit {head}: {w:#}"),
    );
    f.assert_none();
}

/// The last finish skipped two worktrees: one for a conflict with main, one
/// for a live claim. Each line says why, with the record's reason word.
#[test]
fn a_skipped_worktree_reads_skipped_with_its_reason() {
    let p = Project::new("skipped");
    let cf = p.sibling("wt-conflict");
    let lv = p.sibling("wt-live");
    p.sealed_and_done(
        &cf,
        "cf",
        "scf",
        "a.txt",
        &numbered("a", &[(5, "a 5 from wt-conflict")]),
    );
    p.sealed_and_done(
        &lv,
        "lv",
        "slv",
        "c.txt",
        &numbered("c", &[(2, "c 2 from wt-live")]),
    );
    p.ok(
        &lv,
        Some("holder"),
        &[
            "spec",
            "add",
            "--id",
            "open-l",
            "--title",
            "still working",
            "--claim",
        ],
    );
    p.sealed_and_done(
        &p.main,
        "mn",
        "smain",
        "a.txt",
        &numbered("a", &[(5, "a 5 from main")]),
    );
    let _ = p.finish();
    let human = p.human();
    let v = p.json();
    let mut f = Failures::default();
    match worktree_block(&human) {
        Some(block) => {
            check_line(
                &mut f,
                &block,
                "wt-conflict",
                "../wt-conflict",
                "wt-conflict",
                1,
                "skipped: conflict",
            );
            check_line(
                &mut f,
                &block,
                "wt-live",
                "../wt-live",
                "wt-live",
                1,
                "skipped: live claim",
            );
        }
        None => f.check(false, || format!("a Worktrees block:\n{human}")),
    }
    for (id, reason) in [("wt-conflict", "conflict"), ("wt-live", "live claim")] {
        let w = item(&v, id).unwrap_or(Value::Null);
        f.check(
            w["state"]["kind"] == "skipped" && w["state"]["reason"] == reason,
            || format!("json {id}: state skipped, reason {reason}: {w:#}"),
        );
    }
    f.assert_none();
}

/// Finding 315 (Amis, schema-refusal-313): a worktree whose specs are all
/// still open reads "waiting: N open spec(s)", JSON `{kind: "waiting",
/// open_specs: N}`, its sealed path count unchanged. Ready wins over
/// waiting: a worktree with a done spec and an open one reads ready.
#[test]
fn a_worktree_with_only_open_specs_reads_waiting() {
    let p = Project::new("waiting");
    let w = p.sibling("wt-wait");
    let mix = p.sibling("wt-mix");
    p.ok(
        &w,
        Some("aw"),
        &["spec", "add", "--id", "sw", "--title", "sw", "--claim"],
    );
    write(&w.join("a.txt"), &numbered("a", &[(2, "a 2 from wt-wait")]));
    p.ok(
        &w,
        Some("aw"),
        &[
            "seal", "-s", "work", "--agent", "aw", "--spec", "sw", "--paths", "a.txt",
        ],
    );
    p.sealed_and_done(
        &mix,
        "am",
        "sdone",
        "b.txt",
        &numbered("b", &[(3, "b 3 from wt-mix")]),
    );
    p.ok(
        &mix,
        Some("am2"),
        &[
            "spec", "add", "--id", "sopen", "--title", "sopen", "--claim",
        ],
    );
    let human = p.human();
    let v = p.json();
    let mut f = Failures::default();
    match worktree_block(&human) {
        Some(block) => {
            check_line(
                &mut f,
                &block,
                "wt-wait",
                "../wt-wait",
                "wt-wait",
                1,
                "waiting: 1 open spec(s)",
            );
            check_line(
                &mut f,
                &block,
                "wt-mix",
                "../wt-mix",
                "wt-mix",
                1,
                "ready: 1 done spec(s)",
            );
        }
        None => f.check(false, || format!("a Worktrees block:\n{human}")),
    }
    let w = item(&v, "wt-wait").unwrap_or(Value::Null);
    f.check(
        w["state"]["kind"] == "waiting" && w["state"]["open_specs"] == 1 && w["sealed_paths"] == 1,
        || format!("json wt-wait: state waiting with open_specs 1, sealed_paths 1: {w:#}"),
    );
    f.check(w["state"].get("done_specs").is_none(), || {
        format!("a waiting state carries no done_specs key: {w:#}")
    });
    let m = item(&v, "wt-mix").unwrap_or(Value::Null);
    f.check(
        m["state"]["kind"] == "ready" && m["state"]["done_specs"] == 1,
        || format!("json wt-mix: ready wins over waiting: {m:#}"),
    );
    f.assert_none();
}

/// Finding 320 (Bri's 0.4.8 S1 persona run): init leaves its generated
/// files uncommitted, a worktree made from HEAD then has no
/// .claude/settings.json, so no hook runs there and an agent's edits are
/// never sealed. Main's status must not read "nothing new": the worktree
/// reads `unsealed` with its change count (a tracked file modified, an
/// untracked file added: 2), and says no writ hook runs there.
#[test]
#[ignore = "finding 320: a worktree with unsealed changes and no hooks reads nothing new (0.4.8 freeze, Amis)"]
fn a_worktree_with_unsealed_changes_and_no_hooks_reads_unsealed_with_the_reason() {
    let p = Project::new_with("unsealed-nohook", false);
    let wt = p.sibling("wt");
    assert!(
        !wt.join(".claude/settings.json").exists(),
        "fixture: no hooks in the worktree"
    );
    write(
        &wt.join("a.txt"),
        &numbered("a", &[(4, "a 4 edited in wt")]),
    );
    write(&wt.join("new.txt"), "new in wt\n");
    let human = p.human();
    let v = p.json();
    let mut f = Failures::default();
    let line = worktree_block(&human)
        .and_then(|b| line_for(&b, "wt"))
        .unwrap_or_default();
    let low = line.to_lowercase();
    f.check(
        !line.trim_end().ends_with("nothing new")
            && low.contains("unsealed")
            && line.contains("2 change")
            && low.contains("hook"),
        || format!("320: the wt line reads unsealed with 2 changes and says no hook runs there: {line:?}\n{human}"),
    );
    let w = item(&v, "wt").unwrap_or(Value::Null);
    f.check(
        w["state"]["kind"] == "unsealed" && w["state"]["changes"] == 2,
        || format!("320: json state unsealed with changes 2: {w:#}"),
    );
    f.check(
        w["state"].to_string().to_lowercase().contains("hook"),
        || format!("320: the json state carries the no hook reason: {w:#}"),
    );
    f.assert_none();
}

/// Finding 320, the same with the generated files committed: the hooks are
/// in the worktree, but a hand edit there was never sealed. It reads
/// unsealed with its count, and no hook reason (the hooks exist).
#[test]
#[ignore = "finding 320: a worktree with unsealed changes reads nothing new (0.4.8 freeze, Amis)"]
fn a_worktree_with_unsealed_changes_and_hooks_reads_unsealed_without_the_hook_reason() {
    let p = Project::new("unsealed-hooks");
    let wt = p.sibling("wt");
    assert!(
        wt.join(".claude/settings.json").exists(),
        "fixture: hooks in the worktree"
    );
    write(
        &wt.join("a.txt"),
        &numbered("a", &[(4, "a 4 edited in wt")]),
    );
    write(&wt.join("new.txt"), "new in wt\n");
    let human = p.human();
    let v = p.json();
    let mut f = Failures::default();
    let line = worktree_block(&human)
        .and_then(|b| line_for(&b, "wt"))
        .unwrap_or_default();
    let low = line.to_lowercase();
    f.check(
        low.contains("unsealed") && line.contains("2 change") && !low.contains("hook"),
        || {
            format!(
                "320: the wt line reads unsealed with 2 changes, no hook reason: {line:?}\n{human}"
            )
        },
    );
    let w = item(&v, "wt").unwrap_or(Value::Null);
    f.check(
        w["state"]["kind"] == "unsealed"
            && w["state"]["changes"] == 2
            && !w["state"].to_string().to_lowercase().contains("hook"),
        || format!("320: json state unsealed, changes 2, no hook reason: {w:#}"),
    );
    f.assert_none();
}

#[test]
fn a_worktree_with_nothing_sealed_reads_nothing_new() {
    let p = Project::new("nothing");
    p.sibling("wt-idle");
    let human = p.human();
    let v = p.json();
    let mut f = Failures::default();
    match worktree_block(&human) {
        Some(block) => check_line(
            &mut f,
            &block,
            "wt-idle",
            "../wt-idle",
            "wt-idle",
            0,
            "nothing new",
        ),
        None => f.check(false, || format!("a Worktrees block:\n{human}")),
    }
    let w = item(&v, "wt-idle").unwrap_or(Value::Null);
    f.check(
        w["state"]["kind"] == "nothing_new" && w["sealed_paths"] == 0,
        || format!("json state nothing_new, sealed_paths 0: {w:#}"),
    );
    f.assert_none();
}

/// A removed worktree with done uncommitted specs is listed as gone until
/// the next finish folds it; after that it is not listed.
#[test]
fn a_removed_worktree_reads_gone_until_the_next_finish_folds_it() {
    let p = Project::new("gone");
    let g = p.sibling("wt-gone");
    p.sealed_and_done(
        &g,
        "gn",
        "sgn",
        "b.txt",
        &numbered("b", &[(4, "b 4 from wt-gone")]),
    );
    p.git(
        &p.main,
        &["worktree", "remove", "--force", g.to_str().unwrap()],
    );
    let human = p.human();
    let v = p.json();
    let mut f = Failures::default();
    match worktree_block(&human) {
        Some(block) => {
            let l = line_for(&block, "wt-gone").unwrap_or_default();
            f.check(
                l.trim_end().ends_with("gone: folds at the next finish"),
                || format!("wt-gone reads gone: {l:?}\n{human}"),
            );
        }
        None => f.check(false, || format!("a Worktrees block:\n{human}")),
    }
    let w = item(&v, "wt-gone").unwrap_or(Value::Null);
    f.check(w["state"]["kind"] == "gone", || {
        format!("json state gone: {w:#}")
    });
    let out = p.finish();
    f.check(out.status.success(), || {
        format!("finish folds the gone worktree:\n{}", text(&out))
    });
    let after = p.human();
    f.check(
        worktree_block(&after).is_none_or(|b| line_for(&b, "wt-gone").is_none()),
        || format!("after the fold wt-gone is no longer listed:\n{after}"),
    );
    f.check(item(&p.json(), "wt-gone").is_none(), || {
        "json no longer lists wt-gone".to_string()
    });
    f.assert_none();
}

// ── No worktrees ───────────────────────────────────────────────────────

#[test]
fn with_no_worktrees_json_carries_an_empty_array() {
    let p = Project::new("none-json");
    let v = p.json();
    assert_eq!(
        v["worktrees"],
        Value::Array(vec![]),
        "worktrees is [] when there are none: {v:#}"
    );
}

/// Guard (holds on 679d63d): with no worktrees, status prints no Worktrees
/// block.
#[test]
fn guard_with_no_worktrees_status_prints_no_worktrees_block() {
    let p = Project::new("none-human");
    let human = p.human();
    assert!(worktree_block(&human).is_none(), "{human}");
}
