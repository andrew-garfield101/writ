//! Finding 309: a receipt record follows a finish commit amended in its
//! message or identity only (same tree, same parent tree, exactly one
//! record), saying so in one line; a different tree is never matched; and
//! `bench/finish_audit.py` audits the landed (amended) sha. Design doc
//! section 8.5 pointer; CC's ruling 2026-12-28.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

struct Project {
    dir: PathBuf,
    main: PathBuf,
    /// Git identity for every command: (author name, author email,
    /// committer name, committer email).
    ident: [String; 4],
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::env::var_os("WRIT_KEEP_FIXTURES").is_none() {
            let _ = fs::remove_dir_all(&self.dir);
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

fn lines(tag: &str) -> String {
    (1..=10).map(|i| format!("{tag} {i}\n")).collect()
}

impl Project {
    fn new(tag: &str) -> Self {
        Self::with_ident(tag, ["t", "t@example.invalid", "t", "t@example.invalid"])
    }

    fn with_ident(tag: &str, ident: [&str; 4]) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("writ-r309-{tag}-{}-{nanos}", std::process::id()));
        let main = dir.join("main");
        fs::create_dir_all(&main).unwrap();
        fs::create_dir_all(dir.join("home")).unwrap();
        let p = Self {
            dir,
            main,
            ident: ident.map(str::to_string),
        };
        p.git(&p.main, &["init", "-q", "-b", "main"]);
        p.git(&p.main, &["config", "user.name", &p.ident[2]]);
        p.git(&p.main, &["config", "user.email", &p.ident[3]]);
        fs::write(p.main.join("a.txt"), lines("a")).unwrap();
        fs::write(p.main.join("b.txt"), lines("b")).unwrap();
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "-m", "base"]);
        p.ok(&p.main, "human", &["init", "-y", "--bare"]);
        p.git(&p.main, &["add", "-A"]);
        p.git(&p.main, &["commit", "-q", "--no-verify", "-m", "init"]);
        p
    }

    fn env(&self, c: &mut Command) {
        c.env("HOME", self.dir.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", &self.ident[0])
            .env("GIT_AUTHOR_EMAIL", &self.ident[1])
            .env("GIT_COMMITTER_NAME", &self.ident[2])
            .env("GIT_COMMITTER_EMAIL", &self.ident[3])
            .env_remove("GIT_NOTES_REWRITE_REF")
            .env_remove("WRIT_FORMAT")
            .env_remove("WRIT_DIR")
            .env_remove("WRIT_BIN")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
    }

    fn git_out(&self, cwd: &Path, args: &[&str], extra: &[(&str, &str)]) -> Output {
        let mut c = Command::new("git");
        c.args(args).current_dir(cwd);
        self.env(&mut c);
        for (k, v) in extra {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.git_out(cwd, args, &[]);
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn writ(&self, cwd: &Path, agent: &str, args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_writ"));
        c.args(args).current_dir(cwd).env("WRIT_AGENT_ID", agent);
        self.env(&mut c);
        c.output().unwrap()
    }

    fn ok(&self, cwd: &Path, agent: &str, args: &[&str]) -> String {
        let out = self.writ(cwd, agent, args);
        assert!(out.status.success(), "writ {args:?}:\n{}", text(&out));
        text(&out)
    }

    /// Spec `id` (title `title`) by `agent`: changes `path` line 5 to
    /// `with`, seals it and is closed with `summary`.
    fn spec(&self, id: &str, title: &str, agent: &str, path: &str, with: &str, summary: &str) {
        self.ok(
            &self.main,
            agent,
            &["spec", "add", "--id", id, "--title", title, "--claim"],
        );
        let tag = path.trim_end_matches(".txt");
        let t = fs::read_to_string(self.main.join(path))
            .unwrap()
            .replace(&format!("{tag} 5\n"), &format!("{with}\n"));
        fs::write(self.main.join(path), t).unwrap();
        self.ok(
            &self.main,
            agent,
            &[
                "seal", "-s", "work", "--agent", agent, "--spec", id, "--paths", path,
            ],
        );
        self.ok(
            &self.main,
            agent,
            &["spec", "done", id, "--agent", agent, "-s", summary],
        );
    }

    fn head(&self) -> String {
        self.git(&self.main, &["rev-parse", "HEAD"])
    }
}

fn receipt(p: &Project) -> Output {
    p.writ(
        &p.main,
        "human",
        &["handoff", "--commit", "HEAD", "--format", "receipt"],
    )
}

/// A message-only amend: the receipt is rebuilt from the old commit's
/// record, says so, and keeps the recorded survival result.
#[test]
fn f309_a_message_only_amend_keeps_its_receipt() {
    let p = Project::new("a");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    p.ok(&p.main, "human", &["finish", "-y"]);
    let old = p.head();
    let before = receipt(&p);
    assert!(before.status.success(), "{}", text(&before));
    assert!(!text(&before).contains("amended to"), "{}", text(&before));
    p.git(
        &p.main,
        &[
            "commit",
            "-q",
            "--amend",
            "--no-verify",
            "-m",
            "feat: a better subject",
        ],
    );
    let new = p.head();
    let out = receipt(&p);
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    let want = format!(
        "receipt recorded on {}, amended to {}",
        &old[..8],
        &new[..8]
    );
    assert!(t.contains(&want), "{t}");
    assert!(
        t.contains("none lost"),
        "survival lost across the amend: {t}"
    );
    assert!(!t.contains("not recorded"), "{t}");
    assert!(t.contains("s1"), "{t}");
    // The PR form says it too.
    let pr = p.writ(
        &p.main,
        "human",
        &["handoff", "--commit", "HEAD", "--format", "pr"],
    );
    assert!(text(&pr).contains(&want), "{}", text(&pr));
}

/// An amend that changed the tree is a different commit: no record is
/// matched, and nothing claims it was amended.
#[test]
fn f309_an_amend_that_changes_the_tree_is_not_matched() {
    let p = Project::new("b");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    p.ok(&p.main, "human", &["finish", "-y"]);
    fs::write(p.main.join("b.txt"), "changed by hand\n").unwrap();
    p.git(&p.main, &["add", "b.txt"]);
    p.git(
        &p.main,
        &[
            "commit",
            "-q",
            "--amend",
            "--no-verify",
            "-m",
            "feat: amended with a change",
        ],
    );
    let out = receipt(&p);
    let t = text(&out);
    assert!(!t.contains("amended to"), "{t}");
    assert!(
        !out.status.success() || t.contains("not recorded"),
        "a changed tree was matched to the old record: {t}"
    );
}

/// `bench/finish_audit.py` by the landed sha finds the record (its own
/// amended_from rule, the one 309 follows) and audits the commit.
#[test]
fn f309_finish_audit_by_the_landed_sha_finds_the_record() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not found; skipped");
        return;
    }
    let p = Project::new("c");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    p.ok(&p.main, "human", &["finish", "-y"]);
    p.git(
        &p.main,
        &[
            "commit",
            "-q",
            "--amend",
            "--no-verify",
            "-m",
            "feat: landed subject",
        ],
    );
    let new = p.head();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/finish_audit.py");
    let mut c = Command::new("python3");
    c.arg("-I")
        .arg(&script)
        .arg(&new)
        .env("WRIT_AUDIT_REPO", &p.main);
    p.env(&mut c);
    let out = c.output().unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(t.contains("is an amend of finish commit"), "{t}");
    assert!(t.contains("specs=['s1']"), "{t}");
    assert!(!t.contains("no receipt matched"), "{t}");
}
