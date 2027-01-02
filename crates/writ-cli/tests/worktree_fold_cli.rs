//! Sprint 12 item 2: `writ finish` in the main checkout folds each git
//! worktree's sealed paths onto main. CLI assertions from the user's side,
//! written before the finish code (retro rule 1); failing tests are
//! `#[ignore]`d with "item 2".
//!
//! Sources: Haris's design (sprint-12-inputs/haris-worktree-convergence-
//! design.md sections 2 to 4), engine assertions A1 to A11 and rulings 2, 3,
//! 4 and 7 (sprint-12-worktree-convergence.md), and the shape of
//! bench/release_checks/worktree_survival.sh checks 7, 8 and 9.
//!
//! Wording agreed with Haris by message, 2026-12-27 (`<id>` is git's
//! worktree id; `L12`/`R12` are main's HEAD seal and the worktree's newest
//! seal, 12 hex characters):
//! - conflict, stderr, once per skipped worktree: "worktree <id> not
//!   converged: changed in main (seal <L12>) and in <id> (seal <R12>):
//!   <path> lines <a> to <b>; rebase it on main and seal, then finish
//!   again"; the rest is committed and finish exits 1;
//! - live (an open spec there claimed by a running holder): "worktree <id> is
//!   live: spec '<spec>' is claimed by '<holder>', which is still running;
//!   finish again after it stops";
//! - commit body: "Converged worktree <id> (branch <b>): seal <12>, from
//!   <R12>"; stdout: "<id> converged; the branch and worktree can be
//!   removed";
//! - the converge seal: agent `convergence`, no spec, `converged_from
//!   {worktree, branch, base_commit, right_seal, ...}`, signed.
//! A removed worktree's note text waits on CC's ruling; only its lines and
//! exit code are pinned here.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::Value;

/// Ten numbered lines, `<prefix> 1` to `<prefix> 10`, with replacements.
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
    /// `main/` with a.txt, b.txt, c.txt (ten lines each), `writ init -y`, the
    /// init files committed.
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let raw =
            std::env::temp_dir().join(format!("writ-wtfold-{tag}-{}-{nanos}", std::process::id()));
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
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "--no-verify", "-m", "writ init"]);
        p
    }

    /// `git worktree add ../<id> -b <branch>`.
    fn sibling(&self, id: &str, branch: &str) -> PathBuf {
        self.git(
            &self.main,
            &["worktree", "add", "-q", "-b", branch, &format!("../{id}")],
        );
        self.base.join(id)
    }

    /// The Claude Code layout `.claude/worktrees/<id>`, branch
    /// `worktree-<id>`.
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
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("WRIT_AGENT_ID", a);
        }
        c
    }

    /// `writ` with no git identity anywhere: the four GIT_AUTHOR_* and
    /// GIT_COMMITTER_* variables removed (finding 304: finish reads them
    /// first, as git does). The fixture HOME has no global git config.
    fn writ_no_identity(&self, cwd: &Path, args: &[&str]) -> Output {
        self.cmd(self.bin.join("writ").to_str().unwrap(), cwd, None)
            .env_remove("GIT_AUTHOR_NAME")
            .env_remove("GIT_AUTHOR_EMAIL")
            .env_remove("GIT_COMMITTER_NAME")
            .env_remove("GIT_COMMITTER_EMAIL")
            .args(args)
            .output()
            .unwrap()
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

    /// In `cwd`, `agent` opens spec `spec`, writes `rel`, seals it and marks
    /// the spec done. Returns the seal's full id.
    fn sealed_and_done(
        &self,
        cwd: &Path,
        agent: &str,
        spec: &str,
        rel: &str,
        content: &str,
    ) -> String {
        self.ok(
            cwd,
            Some(agent),
            &["spec", "add", "--id", spec, "--title", spec, "--claim"],
        );
        let id = self.seal(cwd, agent, spec, rel, content);
        self.done(cwd, agent, spec);
        id
    }

    /// `spec done` where the work is (the worktree), as worktree_survival.sh
    /// does. At b3a8866 this fails inside a worktree ("not a writ
    /// repository", the 267 remainder below), and from main it is refused
    /// because main's files lack the worktree's lines (design section 3,
    /// rule 4: a worktree spec is audited against its own worktree). So
    /// every fold test stops here today; once spec done works in a worktree
    /// they fail for their own item 2 reason.
    fn done(&self, cwd: &Path, agent: &str, spec: &str) {
        let out = self.writ(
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
        assert!(
            out.status.success(),
            "fixture: spec done {spec} in {} failed (267 remainder until item 1 closes it):\n{}",
            cwd.display(),
            text(&out)
        );
    }

    /// `agent` writes `rel` in `cwd` and seals it under `spec` (open).
    fn seal(&self, cwd: &Path, agent: &str, spec: &str, rel: &str, content: &str) -> String {
        write(&cwd.join(rel), content);
        self.ok(
            cwd,
            Some(agent),
            &[
                "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", rel,
            ],
        );
        self.seals()
            .into_iter()
            .find(|s| s["spec_id"] == spec)
            .and_then(|s| s["id"].as_str().map(str::to_string))
            .expect("the seal is in main's store")
    }

    /// Every seal in the store, newest first.
    fn seals(&self) -> Vec<Value> {
        let out = self.writ(
            &self.main,
            None,
            &["log", "--all", "--format", "json", "--limit", "500"],
        );
        let mut v: Vec<Value> = serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        v.sort_by(|a, b| b["timestamp"].as_str().cmp(&a["timestamp"].as_str()));
        v
    }

    fn convergence_seals(&self) -> Vec<Value> {
        self.seals()
            .into_iter()
            .filter(|s| s["agent"]["id"] == "convergence")
            .collect()
    }

    fn head(&self) -> String {
        self.git(&self.main, &["rev-parse", "HEAD"])
            .trim()
            .to_string()
    }

    fn head_file(&self, rel: &str) -> String {
        self.git(&self.main, &["show", &format!("HEAD:{rel}")])
    }

    /// `writ finish -y` in main as a person.
    fn finish(&self) -> Output {
        self.writ(&self.main, None, &["finish", "-y"])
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

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn short(id: &str) -> &str {
    &id[..12]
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

/// The two worktree shape of worktree_survival.sh: `wt-sib` (sibling,
/// branch `wt-sib`) seals two lines added to a.txt; `cc` (Claude Code
/// layout, branch `worktree-cc`) seals two lines added to b.txt; both specs
/// done in their worktrees. Returns (project, sib seal, cc seal).
fn two_worktrees(tag: &str) -> (Project, PathBuf, PathBuf, String, String) {
    let p = Project::new(tag);
    let sib = p.sibling("wt-sib", "wt-sib");
    let cc = p.claude_layout("cc");
    let sib_seal = p.sealed_and_done(
        &sib,
        "sib",
        "sib",
        "a.txt",
        &format!("{}sib line 11\nsib line 12\n", numbered("a", &[])),
    );
    let cc_seal = p.sealed_and_done(
        &cc,
        "cc",
        "cc",
        "b.txt",
        &format!("{}cc row 11\ncc row 12\n", numbered("b", &[])),
    );
    (p, sib, cc, sib_seal, cc_seal)
}

// ── Checks 7, 8 and 9 of worktree_survival.sh ──────────────────────────

#[test]
fn finish_in_main_commits_a_sibling_worktrees_sealed_lines() {
    let (p, _, _, _, _) = two_worktrees("sib");
    let before = p.head();
    let out = p.finish();
    assert!(out.status.success(), "finish exits 0:\n{}", text(&out));
    assert_ne!(p.head(), before, "finish made a commit:\n{}", text(&out));
    assert!(
        p.head_file("a.txt").ends_with("sib line 11\nsib line 12\n"),
        "HEAD:a.txt has the sibling's sealed lines:\n{}\n{}",
        p.head_file("a.txt"),
        text(&out)
    );
}

#[test]
fn finish_in_main_commits_a_removed_worktrees_sealed_lines_from_the_store() {
    let (p, _, cc, _, _) = two_worktrees("removed");
    p.git(
        &p.main,
        &["worktree", "remove", "--force", cc.to_str().unwrap()],
    );
    assert!(!cc.exists(), "fixture: the worktree is gone");
    let out = p.finish();
    assert!(
        out.status.success(),
        "finish exits 0 with the worktree gone:\n{}",
        text(&out)
    );
    assert!(
        p.head_file("b.txt").ends_with("cc row 11\ncc row 12\n"),
        "HEAD:b.txt has the removed worktree's sealed lines:\n{}\n{}",
        p.head_file("b.txt"),
        text(&out)
    );
}

#[test]
fn the_fold_commit_holds_no_claude_worktrees_path_and_survival_is_green() {
    let (p, _, _, _, _) = two_worktrees("clean-commit");
    let before = p.head();
    let out = p.finish();
    let mut f = Failures::default();
    f.check(p.head() != before, || {
        format!("finish made a commit:\n{}", text(&out))
    });
    let files = p.git(&p.main, &["show", "--name-only", "--format=", "HEAD"]);
    f.check(!files.contains(".claude/worktrees/"), || {
        format!("the commit holds no .claude/worktrees/ path: {files}")
    });
    let s = p.writ(&p.main, None, &["doctor", "--survival", "--format", "json"]);
    let v: Value = serde_json::from_slice(&s.stdout).unwrap_or(Value::Null);
    let line = v["survival"].as_str().unwrap_or_default().to_string();
    f.check(
        s.status.success() && line.contains("survival green"),
        || format!("survival is green after the fold: {line}\n{}", text(&s)),
    );
    f.assert_none();
}

// ── The converge seal ──────────────────────────────────────────────────

#[test]
fn one_signed_converge_seal_per_worktree_names_its_inputs() {
    let (p, _, _, sib_seal, cc_seal) = two_worktrees("converge-seal");
    let out = p.finish();
    let conv = p.convergence_seals();
    let mut f = Failures::default();
    f.check(conv.len() == 2, || {
        format!(
            "one converge seal per worktree, 2; got {}:\n{}",
            conv.len(),
            text(&out)
        )
    });
    for (id, right, branch) in [
        ("wt-sib", &sib_seal, "wt-sib"),
        ("cc", &cc_seal, "worktree-cc"),
    ] {
        let Some(s) = conv.iter().find(|s| s["converged_from"]["worktree"] == id) else {
            f.check(false, || {
                format!("a converge seal names worktree {id}: {conv:#?}")
            });
            continue;
        };
        let sid = s["id"].as_str().unwrap_or_default().to_string();
        f.check(s["spec_id"].is_null(), || {
            format!("{id}: the converge seal has no spec: {s:#}")
        });
        let cf = &s["converged_from"];
        f.check(cf["right_seal"] == right.as_str(), || {
            format!("{id}: right_seal is the worktree's newest seal {right}: {cf:#}")
        });
        f.check(cf["branch"] == branch, || {
            format!("{id}: branch {branch}: {cf:#}")
        });
        f.check(
            cf["base_commit"].as_str().is_some_and(|c| c.len() >= 40),
            || format!("{id}: base_commit is a full sha: {cf:#}"),
        );
        let v = p.writ(&p.main, None, &["verify", "--seal", &sid]);
        f.check(v.status.success(), || {
            format!(
                "{id}: `writ verify --seal {sid}` passes (converged_from is signed):\n{}",
                text(&v)
            )
        });
        let line = format!(
            "Converged worktree {id} (branch {branch}): seal {}, from {}",
            short(&sid),
            short(right)
        );
        let body = p.git(&p.main, &["log", "-1", "--format=%B"]);
        f.check(body.contains(&line), || {
            format!("the commit body has {line:?}:\n{body}")
        });
        let done = format!("{id} converged; the branch and worktree can be removed");
        f.check(String::from_utf8_lossy(&out.stdout).contains(&done), || {
            format!("stdout says {done:?}:\n{}", text(&out))
        });
    }
    f.assert_none();
}

#[test]
fn converge_seals_are_never_listed_as_sealed_with_no_spec() {
    let (p, _, _, _, _) = two_worktrees("no-spec");
    let first = p.finish();
    let conv = p.convergence_seals();
    assert!(
        !conv.is_empty(),
        "fixture: the fold wrote converge seals:\n{}",
        text(&first)
    );
    // Main moves on after the fold, so status, doctor and finish have work.
    write(
        &p.main.join("c.txt"),
        &numbered("c", &[(4, "c 4 edited by hand")]),
    );
    let ids: Vec<String> = conv
        .iter()
        .filter_map(|s| s["id"].as_str().map(|i| short(i).to_string()))
        .collect();
    let mut f = Failures::default();
    let status = p.ok(&p.main, None, &["status", "--format", "human"]);
    f.check(!status.contains("Sealed With No Spec"), || {
        format!("status lists no 'Sealed With No Spec' section:\n{status}")
    });
    let doctor = text(&p.writ(&p.main, None, &["doctor", "--format", "json"]));
    f.check(!doctor.contains("sealed with no spec"), || {
        format!("doctor has no sealed-with-no-spec finding:\n{doctor}")
    });
    let dry = text(&p.writ(&p.main, None, &["finish", "--dry-run"]));
    f.check(!dry.contains("sealed with no spec"), || {
        format!("finish --dry-run leaves nothing out as sealed with no spec:\n{dry}")
    });
    for id in &ids {
        for (what, out) in [
            ("status", &status),
            ("doctor", &doctor),
            ("finish --dry-run", &dry),
        ] {
            f.check(!out.contains(id.as_str()), || {
                format!("{what} does not name converge seal {id} as loose work:\n{out}")
            });
        }
    }
    f.assert_none();
}

// ── Skips ──────────────────────────────────────────────────────────────

/// Main's done spec and worktree `wt-x` change a.txt line 5 differently;
/// `wt-x` also sealed d.txt; worktree `wt-y` changed c.txt. The fold skips
/// `wt-x` whole (no a.txt or d.txt change of it lands), lands main and
/// `wt-y`, says why once on stderr, and exits 1.
#[test]
fn a_conflicting_worktree_is_skipped_whole_with_one_line_and_the_rest_lands() {
    let p = Project::new("conflict");
    let x = p.sibling("wt-x", "wt-x");
    let y = p.sibling("wt-y", "wt-y");
    p.ok(
        &x,
        Some("ax"),
        &["spec", "add", "--id", "sx", "--title", "sx", "--claim"],
    );
    p.seal(
        &x,
        "ax",
        "sx",
        "a.txt",
        &numbered("a", &[(5, "a 5 from wt-x")]),
    );
    let x_seal = p.seal(&x, "ax", "sx", "d.txt", "d from wt-x\n");
    p.done(&x, "ax", "sx");
    p.sealed_and_done(
        &y,
        "ay",
        "sy",
        "c.txt",
        &numbered("c", &[(9, "c 9 from wt-y")]),
    );
    p.sealed_and_done(
        &p.main,
        "am",
        "sm",
        "a.txt",
        &numbered("a", &[(5, "a 5 from main")]),
    );
    // L12: the newest main seal that changed the path (sm's), never a
    // converge seal.
    let main_seal = p
        .seals()
        .into_iter()
        .find(|s| s["spec_id"] == "sm")
        .and_then(|s| s["id"].as_str().map(str::to_string))
        .expect("sm's seal");
    let out = p.finish();
    let err = stderr(&out);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let mut f = Failures::default();
    f.check(out.status.code() == Some(1), || {
        format!("finish exits 1:\n{}", text(&out))
    });
    let a = p.head_file("a.txt");
    f.check(
        a.contains("a 5 from main") && !a.contains("a 5 from wt-x"),
        || format!("main's line lands, wt-x's does not:\n{a}"),
    );
    f.check(
        !p.git(&p.main, &["ls-tree", "--name-only", "HEAD"])
            .lines()
            .any(|l| l == "d.txt"),
        || "wt-x is skipped whole: d.txt is not committed".to_string(),
    );
    f.check(p.head_file("c.txt").contains("c 9 from wt-y"), || {
        format!("wt-y lands:\n{}", p.head_file("c.txt"))
    });
    // The Worktrees block on stdout (CC's rulings on the 0.4.8-fold-ux
    // review, agreed with Haris): one line, the worktree's directory, the
    // line numbers, and a fix that works on sealed, uncommitted edits.
    let want = format!(
        "  ✗ worktree wt-x (../wt-x) not converged: changed in main (seal {}) and in wt-x (seal {}): a.txt line 5; in ../wt-x, take main's a.txt line 5 into your copy and seal it with `writ seal --spec sx --paths a.txt`, then finish again",
        short(&main_seal),
        short(&x_seal)
    );
    f.check(stdout.lines().filter(|l| *l == want).count() == 1, || {
        format!("one stdout line {want:?}\n--- stdout\n{stdout}")
    });
    f.check(stdout.contains("\nWorktrees:\n"), || {
        format!("a Worktrees: block:\n{stdout}")
    });
    // stderr holds only the closing line: no "error:" prefix, exit 1.
    let closing =
        "finish committed 2 spec(s) and skipped 1 worktree(s): wt-x (a.txt); see the lines above";
    f.check(err.lines().filter(|l| *l == closing).count() == 1, || {
        format!("stderr closes with {closing:?}\n--- stderr\n{err}")
    });
    f.check(
        !err.contains("not converged") && !err.contains("error:"),
        || format!("stderr has no skip line and no 'error:':\n{err}"),
    );
    let body = p.git(&p.main, &["log", "-1", "--format=%B"]);
    f.check(
        body.contains("Converged worktree wt-y") && !body.contains("Converged worktree wt-x"),
        || format!("the receipt converges wt-y only:\n{body}"),
    );
    f.assert_none();
}

/// A worktree with an open spec claimed by a running process is live: it
/// is skipped with one line, its done work does not land, the rest lands.
#[test]
fn a_live_worktree_is_skipped_with_one_line() {
    let p = Project::new("live");
    let x = p.sibling("wt-live", "wt-live");
    let y = p.sibling("wt-ok", "wt-ok");
    p.sealed_and_done(
        &x,
        "ax",
        "sx",
        "a.txt",
        &numbered("a", &[(2, "a 2 from wt-live")]),
    );
    // An open spec there, claimed by the writ process whose parent is this
    // test, which is running.
    p.ok(
        &x,
        Some("holder"),
        &[
            "spec",
            "add",
            "--id",
            "open-x",
            "--title",
            "still working",
            "--claim",
        ],
    );
    p.sealed_and_done(
        &y,
        "ay",
        "sy",
        "c.txt",
        &numbered("c", &[(3, "c 3 from wt-ok")]),
    );
    let out = p.finish();
    let err = stderr(&out);
    let mut f = Failures::default();
    f.check(out.status.code() == Some(1), || {
        format!("finish exits 1:\n{}", text(&out))
    });
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let want = "  ✗ worktree wt-live (../wt-live) is live: spec 'open-x' is claimed by 'holder', which is still running; finish again after it stops";
    f.check(stdout.lines().filter(|l| *l == want).count() == 1, || {
        format!("one stdout line {want:?}\n--- stdout\n{stdout}")
    });
    // 300: the done spec left out says why, not "not done yet".
    for line in [
        "Left out: in a worktree that was skipped (1):",
        "  ·  a.txt (spec sx): its worktree wt-live was skipped, live claim",
        "  ⚠ open-x (claimed by a running process)",
    ] {
        f.check(stdout.lines().any(|l| l == line), || {
            format!("stdout has {line:?}\n--- stdout\n{stdout}")
        });
    }
    f.check(!stdout.contains("not done yet"), || {
        format!("300: sx is done; no 'not done yet':\n{stdout}")
    });
    let closing =
        "finish committed 1 spec(s) and skipped 1 worktree(s): wt-live; see the lines above";
    f.check(err.lines().filter(|l| *l == closing).count() == 1, || {
        format!("stderr closes with {closing:?}\n--- stderr\n{err}")
    });
    f.check(!p.head_file("a.txt").contains("a 2 from wt-live"), || {
        format!(
            "the live worktree's done work does not land:\n{}",
            p.head_file("a.txt")
        )
    });
    f.check(p.head_file("c.txt").contains("c 3 from wt-ok"), || {
        format!("the other worktree lands:\n{}", p.head_file("c.txt"))
    });
    f.assert_none();
}

/// Finding 299: the first finish folds the worktree and then its commit
/// fails (no git identity); the retry commits what the worktree sealed,
/// says so, and the body keeps its Converged line, never "nothing new to
/// converge".
#[test]
fn a_finish_retried_after_a_failed_commit_still_reports_the_fold() {
    let p = Project::new("f299");
    let sib = p.sibling("wt-sib", "wt-sib");
    let sib_seal = p.sealed_and_done(
        &sib,
        "sib",
        "sib",
        "a.txt",
        &format!("{}sib line 11\n", numbered("a", &[])),
    );
    p.git(&p.main, &["config", "--unset", "user.name"]);
    p.git(&p.main, &["config", "--unset", "user.email"]);
    let before = p.head();
    let first = p.writ_no_identity(&p.main, &["finish", "-y"]);
    assert!(
        !first.status.success() && p.head() == before,
        "fixture: the first commit fails with no git identity:\n{}",
        text(&first)
    );
    p.git(&p.main, &["config", "user.name", "fixture"]);
    p.git(
        &p.main,
        &["config", "user.email", "fixture@example.invalid"],
    );
    let retry = p.finish();
    let stdout = String::from_utf8_lossy(&retry.stdout).to_string();
    let mut f = Failures::default();
    f.check(retry.status.success() && p.head() != before, || {
        format!("the retry commits:\n{}", text(&retry))
    });
    let line = "  ✓ worktree wt-sib (../wt-sib): committed what it sealed (a.txt)";
    f.check(stdout.lines().any(|l| l == line), || {
        format!("the retry says {line:?}\n{stdout}")
    });
    f.check(!text(&retry).contains("nothing new to converge"), || {
        format!(
            "never 'nothing new to converge' while a fold is pending:\n{}",
            text(&retry)
        )
    });
    let body = p.git(&p.main, &["log", "-1", "--format=%B"]);
    let conv = format!("Converged worktree wt-sib (branch wt-sib): seal ");
    f.check(
        body.contains(&conv) && body.contains(&format!(", from {}", short(&sib_seal))),
        || format!("the body keeps the Converged line:\n{body}"),
    );
    f.check(p.head_file("a.txt").contains("sib line 11"), || {
        format!("the worktree's line lands:\n{}", p.head_file("a.txt"))
    });
    f.assert_none();
}

/// The dry run prints the same Worktrees block: → for what it would
/// commit (no base hash), ✗ for a skip, and the closing line on stderr.
#[test]
fn the_dry_run_prints_the_worktrees_block_and_its_closing_line() {
    let p = Project::new("dry-block");
    let ok = p.sibling("wt-ok", "wt-ok");
    let live = p.sibling("wt-live", "wt-live");
    p.sealed_and_done(
        &ok,
        "ao",
        "so",
        "c.txt",
        &numbered("c", &[(3, "c 3 from wt-ok")]),
    );
    p.sealed_and_done(
        &live,
        "al",
        "sl",
        "b.txt",
        &numbered("b", &[(2, "b 2 from wt-live")]),
    );
    p.ok(
        &live,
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
    let out = p.writ(&p.main, None, &["finish", "--dry-run"]);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let err = stderr(&out);
    let mut f = Failures::default();
    f.check(out.status.code() == Some(1), || {
        format!("the dry run exits 1:\n{}", text(&out))
    });
    for line in [
        "Worktrees:",
        "  → would commit c.txt from worktree wt-ok (../wt-ok)",
        "  ✗ worktree wt-live (../wt-live) is live: spec 'open-l' is claimed by 'holder', which is still running; finish again after it stops",
    ] {
        f.check(stdout.lines().any(|l| l == line), || format!("stdout has {line:?}\n{stdout}"));
    }
    let block = stdout.find("Worktrees:").unwrap_or(usize::MAX);
    let dry = stdout.find("DRY RUN").unwrap_or(0);
    f.check(block < dry, || {
        format!("the block comes before DRY RUN:\n{stdout}")
    });
    f.check(!stdout.contains("(base "), || {
        format!("no base hash in human output:\n{stdout}")
    });
    let closing =
        "finish would commit 1 spec(s) and skip 1 worktree(s): wt-live; see the lines above";
    f.check(err.lines().filter(|l| *l == closing).count() == 1, || {
        format!("stderr closes with {closing:?}\n--- stderr\n{err}")
    });
    f.assert_none();
}

// ── A second finish, survival, 249 ─────────────────────────────────────

#[test]
fn a_second_finish_with_no_new_seal_is_a_no_op() {
    let (p, _, _, _, _) = two_worktrees("second");
    let first = p.finish();
    let conv = p.convergence_seals().len();
    assert!(
        conv > 0,
        "fixture: the first finish folded:\n{}",
        text(&first)
    );
    let head = p.head();
    std::thread::sleep(Duration::from_millis(1100));
    let second = p.finish();
    let mut f = Failures::default();
    f.check(second.status.success(), || {
        format!("the second finish exits 0:\n{}", text(&second))
    });
    f.check(p.head() == head, || {
        format!("HEAD does not move:\n{}", text(&second))
    });
    f.check(p.convergence_seals().len() == conv, || {
        format!(
            "no new converge seal ({} then {}):\n{}",
            conv,
            p.convergence_seals().len(),
            text(&second)
        )
    });
    f.assert_none();
}

/// Finding 249 with a fold: main's done spec and a worktree both changed
/// b.txt, on different lines. Finish commits b.txt with both changes; the
/// main spec's own sealed version (without the worktree's line) is never
/// what lands, and survival is green.
#[test]
fn a_done_main_spec_sharing_a_path_never_puts_back_the_pre_fold_version() {
    let p = Project::new("f249");
    let x = p.sibling("wt-249", "wt-249");
    p.sealed_and_done(
        &x,
        "ax",
        "sx",
        "b.txt",
        &numbered("b", &[(9, "b 9 from wt-249")]),
    );
    p.sealed_and_done(
        &p.main,
        "am",
        "sm",
        "b.txt",
        &numbered("b", &[(2, "b 2 from main")]),
    );
    let out = p.finish();
    let b = p.head_file("b.txt");
    let mut f = Failures::default();
    f.check(
        b == numbered("b", &[(2, "b 2 from main"), (9, "b 9 from wt-249")]),
        || {
            format!(
                "HEAD:b.txt has main's line 2 and the worktree's line 9:\n{b}\n{}",
                text(&out)
            )
        },
    );
    let s = p.writ(&p.main, None, &["doctor", "--survival", "--format", "json"]);
    let v: Value = serde_json::from_slice(&s.stdout).unwrap_or(Value::Null);
    f.check(
        v["survival"]
            .as_str()
            .is_some_and(|l| l.contains("survival green")),
        || format!("survival green: {}", v["survival"]),
    );
    f.assert_none();
}

// ── Item 1 remainder, found writing these tests ────────────────────────

/// `writ spec done` inside a worktree finds main's store, as `spec add`,
/// `seal`, `status` and the rest already do at b3a8866.
#[test]
fn spec_done_inside_a_worktree_finds_mains_store() {
    let p = Project::new("done-in-wt");
    let x = p.sibling("wt-done", "wt-done");
    p.ok(
        &x,
        Some("ax"),
        &["spec", "add", "--id", "sx", "--title", "sx", "--claim"],
    );
    p.seal(
        &x,
        "ax",
        "sx",
        "a.txt",
        &numbered("a", &[(1, "a 1 from wt-done")]),
    );
    let out = p.writ(
        &x,
        Some("ax"),
        &[
            "spec",
            "done",
            "sx",
            "--agent",
            "ax",
            "-s",
            "done",
            "--no-seal",
        ],
    );
    assert!(
        out.status.success(),
        "spec done in the worktree exits 0:\n{}",
        text(&out)
    );
    let st = p.ok(&p.main, None, &["spec", "status", "--format", "json"]);
    let v: Value = serde_json::from_str(&st).unwrap();
    let sx = v
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "sx")
        .cloned()
        .unwrap_or(Value::Null);
    assert!(
        sx["status"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("complete")),
        "{sx:#}"
    );
}

// ── Guards (pass on b3a8866) ───────────────────────────────────────────

/// Guard: seals made with no worktree carry neither `origin` nor
/// `converged_from`, keep their hash, and verify (ruling 4).
#[test]
fn guard_a_plain_seal_has_no_origin_and_verifies() {
    let p = Project::new("plain");
    let id = p.sealed_and_done(
        &p.main,
        "am",
        "sm",
        "a.txt",
        &numbered("a", &[(1, "a 1 edited")]),
    );
    let out = p.ok(&p.main, None, &["show", &id, "--format", "json"]);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert!(
        v.get("origin").is_none() && v.get("converged_from").is_none(),
        "{v:#}"
    );
    let ver = p.writ(&p.main, None, &["verify", "--seal", &id]);
    assert!(ver.status.success(), "{}", text(&ver));
    let chain = p.writ(&p.main, None, &["verify", "--chain"]);
    assert!(chain.status.success(), "{}", text(&chain));
}

/// Guard: a seal made by the released writ 0.4.7 (no origin field) still
/// verifies under this writ. Runs only where `WRIT_OLD_BIN` names a 0.4.7
/// binary; elsewhere it checks nothing.
#[test]
fn guard_a_pre_0_4_8_seal_still_verifies() {
    let Some(old) = std::env::var_os("WRIT_OLD_BIN") else {
        return;
    };
    let p = Project::new("old");
    write(
        &p.main.join("a.txt"),
        &numbered("a", &[(1, "a 1 by 0.4.7")]),
    );
    let run_old = |args: &[&str]| {
        p.cmd(old.to_str().unwrap(), &p.main, Some("old"))
            .args(args)
            .output()
            .unwrap()
    };
    assert!(
        run_old(&["spec", "add", "--id", "so", "--title", "so", "--claim"])
            .status
            .success()
    );
    let s = run_old(&[
        "seal", "-s", "old", "--agent", "old", "--spec", "so", "--paths", "a.txt",
    ]);
    assert!(s.status.success(), "{}", text(&s));
    let id = p
        .seals()
        .into_iter()
        .find(|s| s["spec_id"] == "so")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ver = p.writ(&p.main, None, &["verify", "--seal", &id]);
    assert!(
        ver.status.success(),
        "a 0.4.7 seal verifies under this writ:\n{}",
        text(&ver)
    );
}

/// Finding 305: inside one worktree, spec sb deletes one of two lines spec
/// sa sealed, on purpose: sb's seal held both in its recorded base and keeps
/// the other, so it saw sa's work (survival's informed removal rule). The
/// fold is not a loss: the worktree converges, HEAD lacks the removed line
/// and keeps the other, survival is green and no finding names the line.
/// Ruling (CC, 2026-12-28): the fold excuses any informed removal (the
/// remover's recorded base held the line); survival's gate at finish is
/// stricter, since another spec's removal counts only when the remover's
/// version shows it saw the adder's work. So removing another spec's ONLY
/// added line folds but reads red at finish, as it does in main; this test
/// uses the case both agree on (sb keeps one of sa's two lines).
#[test]
fn f305_an_informed_removal_inside_one_worktree_converges() {
    let p = Project::new("f305");
    let wt = p.sibling("wt-r", "wt-r");
    p.sealed_and_done(
        &wt,
        "ra",
        "sa",
        "a.txt",
        &numbered("a", &[]).replace("a 5\n", "a 5\na 5 from sa\na 5 kept from sa\n"),
    );
    // sb's agent removes sa's line on purpose: the seal records the removal
    // (`--allow-removals`, the override a person or agent uses for it).
    p.ok(
        &wt,
        Some("rb"),
        &["spec", "add", "--id", "sb", "--title", "sb", "--claim"],
    );
    write(
        &wt.join("a.txt"),
        &numbered("a", &[]).replace("a 5\n", "a 5\na 5 kept from sa\n"),
    );
    p.ok(
        &wt,
        Some("rb"),
        &[
            "seal",
            "-s",
            "remove sa's line",
            "--agent",
            "rb",
            "--spec",
            "sb",
            "--paths",
            "a.txt",
            "--allow-removals",
            "a.txt",
        ],
    );
    p.done(&wt, "rb", "sb");
    let out = p.finish();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let mut f = Failures::default();
    f.check(out.status.success(), || {
        format!("305: finish exits 0:\n{}", text(&out))
    });
    let line = "  ✓ worktree wt-r (../wt-r): committed what it sealed (a.txt)";
    f.check(stdout.lines().any(|l| l == line), || {
        format!("305: {line:?}\n{stdout}")
    });
    let head = p.head_file("a.txt");
    f.check(
        !head.contains("a 5 from sa\n") && head.contains("a 5 kept from sa\n"),
        || format!("305: HEAD lacks the removed line and keeps the other:\n{head}"),
    );
    let doc = p.writ(&p.main, None, &["doctor", "--survival", "--format", "json"]);
    let v: Value = serde_json::from_slice(&doc.stdout).unwrap_or_default();
    f.check(
        v["survival"]
            .as_str()
            .is_some_and(|s| s.contains("survival green")),
        || format!("305: survival green: {}", v["survival"]),
    );
    f.check(
        !v["findings"].to_string().contains("a 5 from sa\\\""),
        || format!("305: no finding names the removed line: {}", v["findings"]),
    );
    f.assert_none();
}
