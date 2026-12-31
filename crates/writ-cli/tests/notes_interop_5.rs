//! Sprint 12 item 5: `writ finish` writes one git note per commit under
//! `refs/notes/writ` (N1 to N10). Plan, field list and rulings:
//! TEAM_WRIT_DOCS/docs/sprints/sprint-12-inputs/haris-worktree-convergence-design.md
//! section 8, and djo-notes-interop.md section 0 (the one field list).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use serde_json::Value;

const NOTES_REF: &str = "refs/notes/writ";
const CAP: usize = 64 * 1024;
const PUSH_LINE: &str =
    "notes: refs/notes/writ written; push them with `git push origin refs/notes/writ`";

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
            std::env::temp_dir().join(format!("writ-n5-{tag}-{}-{nanos}", std::process::id()));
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

    /// The raw note on `rev`, None when it has none.
    fn note_raw(&self, rev: &str) -> Option<String> {
        let out = self.git_out(&self.main, &["notes", "--ref=writ", "show", rev], &[]);
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn note(&self, rev: &str) -> Value {
        let raw = self
            .note_raw(rev)
            .unwrap_or_else(|| panic!("no writ note on {rev}"));
        serde_json::from_str(&raw).unwrap_or_else(|e| panic!("note is not JSON ({e}): {raw}"))
    }

    fn notes_ref_exists(&self) -> bool {
        self.git_out(&self.main, &["show-ref", "--verify", "-q", NOTES_REF], &[])
            .status
            .success()
    }
}

fn seal_ids(note: &Value) -> Vec<String> {
    note["seals"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

/// N1: after a finish, HEAD's note is one JSON object with the agreed
/// fields.
#[test]
fn n1_finish_writes_one_note_with_the_agreed_fields() {
    let p = Project::new("n1");
    // A remote: finish prints the notes push line (ruling (ii), Djo's
    // wording) before "Run `git push` when ready".
    let bare = p.dir.join("origin.git");
    p.git(&p.dir, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    p.git(
        &p.main,
        &["remote", "add", "origin", bare.to_str().unwrap()],
    );
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done one");
    let out = p.writ(&p.main, "human", &["finish", "-y"]);
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    let lines: Vec<&str> = t.lines().collect();
    let at = lines
        .iter()
        .position(|l| *l == PUSH_LINE)
        .unwrap_or_else(|| panic!("no notes push line: {t}"));
    assert!(
        lines[at + 1..]
            .iter()
            .any(|l| l.contains("Run `git push` when ready")),
        "push line not before the git push hint: {t}"
    );
    let head = p.head();
    let n = p.note("HEAD");
    assert_eq!(n["format"], 1, "{n}");
    assert_eq!(n["writ"], env!("CARGO_PKG_VERSION"), "{n}");
    assert!(n["schema"].as_u64().is_some(), "{n}");
    assert_eq!(n["finish_commit"], head.as_str(), "{n}");
    assert_eq!(n["exit"], 0, "{n}");
    let specs = n["specs"].as_array().expect("specs");
    assert_eq!(specs.len(), 1, "{n}");
    assert_eq!(specs[0]["id"], "s1");
    assert_eq!(specs[0]["title"], "Title one");
    assert_eq!(specs[0]["agents"], serde_json::json!(["ag1"]));
    let seals = seal_ids(&n);
    assert_eq!(seals.len(), 1, "{n}");
    assert_eq!(seals[0].len(), 64, "{n}");
    assert_eq!(n["seals"][&seals[0]]["spec"], "s1");
    assert_eq!(n["seals"][&seals[0]]["agent"], "ag1");
    assert_eq!(n["paths"]["a.txt"], serde_json::json!([seals[0]]), "{n}");
    assert_eq!(n["survival"]["verdict"], "green", "{n}");
    // Finish's own gate audits the committing specs: tier "finish".
    assert_eq!(n["survival"]["tier"], "finish", "{n}");
    assert_eq!(n["converged"], serde_json::json!([]), "{n}");
    assert_eq!(n["skipped"], serde_json::json!([]), "{n}");
    assert_eq!(n["truncated"], serde_json::json!([]), "{n}");
}

/// N2: no git identity, no closing summary, no prompt text in the note.
#[test]
fn n2_the_note_carries_no_names_emails_summaries_or_prompts() {
    let p = Project::with_ident(
        "n2",
        [
            "Zelda Authorname",
            "zelda@authormail.invalid",
            "Quentin Committername",
            "quentin@committermail.invalid",
        ],
    );
    // A prompt the hook stashes (UserPromptSubmit).
    let stdin = serde_json::json!({
        "session_id": "00000000-0000-4000-8000-0000000000n2",
        "hook_event_name": "UserPromptSubmit",
        "cwd": p.main.display().to_string(),
        "prompt": "PROMPT_SECRET_TEXT please edit a.txt",
    })
    .to_string();
    let mut c = Command::new(env!("CARGO_BIN_EXE_writ"));
    c.arg("hook").current_dir(&p.main);
    p.env(&mut c);
    c.stdin(Stdio::piped());
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap();
    p.spec(
        "s1",
        "Title one",
        "ag1",
        "a.txt",
        "a 5 by ag1",
        "SUMMARY_SECRET_TEXT",
    );
    let out = p.writ(&p.main, "human", &["finish", "-y"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let raw = p.note_raw("HEAD").expect("a note");
    for secret in [
        "Zelda",
        "Authorname",
        "authormail",
        "Quentin",
        "Committername",
        "committermail",
        "SUMMARY_SECRET_TEXT",
        "PROMPT_SECRET_TEXT",
        "@",
    ] {
        assert!(!raw.contains(secret), "note carries {secret:?}: {raw}");
    }
}

/// N3: the dry run, `--no-notes` and `[notes] write = false` write no note;
/// without a remote the note is written and no push line printed.
#[test]
fn n3_dry_run_no_notes_and_config_off_write_nothing() {
    let p = Project::new("n3a");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    let out = p.writ(&p.main, "human", &["finish", "--dry-run"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!p.notes_ref_exists(), "dry run wrote a note");

    let out = p.writ(&p.main, "human", &["finish", "-y", "--no-notes"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(!p.notes_ref_exists(), "--no-notes wrote a note");
    assert!(!text(&out).contains("notes:"), "{}", text(&out));

    // No remote: the note is written, and no push line printed.
    let p = Project::new("n3c");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    let out = p.writ(&p.main, "human", &["finish", "-y"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(p.note_raw("HEAD").is_some(), "no remote: no note");
    assert!(!text(&out).contains("notes:"), "{}", text(&out));

    let p = Project::new("n3b");
    let cfg = p.main.join(".writ/config.toml");
    let mut c = fs::read_to_string(&cfg).unwrap();
    c.push_str("\n[notes]\nwrite = false\n");
    fs::write(&cfg, c).unwrap();
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    let out = p.writ(&p.main, "human", &["finish", "-y"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(!p.notes_ref_exists(), "[notes] write = false wrote a note");
}

/// N4: a note write that fails prints the one warning; finish still exits
/// 0 with its commit and receipt record.
#[test]
fn n4_a_failed_note_write_is_one_warning_and_never_fails_finish() {
    let p = Project::new("n4");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    let before = p.head();
    let lock = p.main.join(".git/refs/notes/writ.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    let out = p.writ(&p.main, "human", &["finish", "-y"]);
    let t = text(&out);
    assert_eq!(out.status.code(), Some(0), "{t}");
    let head = p.head();
    assert_ne!(head, before, "no commit: {t}");
    let want = format!(
        "warning: could not write writ's note for {} under refs/notes/writ (",
        &head[..8]
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr
        .lines()
        .find(|l| l.contains(&want))
        .unwrap_or_else(|| panic!("no warning line: {t}"));
    assert!(line.ends_with("); the commit is unaffected"), "{line}");
    assert_eq!(
        stderr.lines().filter(|l| l.contains("writ's note")).count(),
        1,
        "{t}"
    );
    assert!(
        p.main.join(format!(".writ/receipts/{head}.json")).is_file(),
        "receipt record missing: {t}"
    );
    let _ = fs::remove_file(&lock);
}

/// A sibling worktree `wt-a` whose done spec inserts `ins` after a.txt
/// line 5, plus main's own done spec inserting `main ins` at the same point
/// (the section 7 R1 shape), or replacing line 5 (`conflict`).
fn worktree_and_main(p: &Project, conflict: bool) {
    let wt = p.dir.join("wt-a");
    p.git(
        &p.main,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "wt-a"],
    );
    let edit = |dir: &Path, from: &str, to: &str| {
        let t = fs::read_to_string(dir.join("a.txt"))
            .unwrap()
            .replace(from, to);
        fs::write(dir.join("a.txt"), t).unwrap();
    };
    p.ok(
        &p.main,
        "mainer",
        &[
            "spec",
            "add",
            "--id",
            "s-main",
            "--title",
            "Main work",
            "--claim",
        ],
    );
    if conflict {
        edit(&p.main, "a 5\n", "a 5 from main\n");
    } else {
        edit(&p.main, "a 5\n", "a 5\nmain ins\n");
    }
    p.ok(
        &p.main,
        "mainer",
        &[
            "seal", "-s", "m", "--agent", "mainer", "--spec", "s-main", "--paths", "a.txt",
        ],
    );
    p.ok(
        &p.main,
        "mainer",
        &["spec", "done", "s-main", "--agent", "mainer", "-s", "m"],
    );
    std::thread::sleep(std::time::Duration::from_millis(20));
    p.ok(
        &wt,
        "wter",
        &[
            "spec",
            "add",
            "--id",
            "s-wt",
            "--title",
            "Worktree work",
            "--claim",
        ],
    );
    if conflict {
        edit(&wt, "a 5\n", "a 5 from wt\n");
    } else {
        edit(&wt, "a 5\n", "a 5\nwt ins\n");
    }
    p.ok(
        &wt,
        "wter",
        &[
            "seal", "-s", "w", "--agent", "wter", "--spec", "s-wt", "--paths", "a.txt",
        ],
    );
    p.ok(
        &wt,
        "wter",
        &["spec", "done", "s-wt", "--agent", "wter", "-s", "w"],
    );
}

/// N5: a folded worktree is named in `converged` with its seals and the
/// resolution; a skipped one in `skipped`, with `exit` 1.
#[test]
fn n5_converged_and_skipped_worktrees_are_in_the_note() {
    let p = Project::new("n5a");
    worktree_and_main(&p, false);
    let out = p.writ(&p.main, "human", &["finish", "-y"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let n = p.note("HEAD");
    let c = &n["converged"][0];
    assert_eq!(c["worktree"], "wt-a", "{n}");
    assert_eq!(c["branch"], "wt-a", "{n}");
    for k in ["base_commit", "left_seal", "right_seal", "converge_seal"] {
        assert!(
            c[k].as_str().is_some_and(|s| !s.is_empty()),
            "{k} missing: {n}"
        );
    }
    let r = &c["resolutions"][0];
    assert_eq!(r["path"], "a.txt", "{n}");
    assert_eq!(r["after_line"], 5, "{n}");
    assert_eq!(r["class"], "both-inserted", "{n}");
    assert_eq!(n["skipped"], serde_json::json!([]), "{n}");
    assert_eq!(n["exit"], 0, "{n}");

    let p = Project::new("n5b");
    worktree_and_main(&p, true);
    let out = p.writ(&p.main, "human", &["finish", "-y"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let n = p.note("HEAD");
    assert_eq!(
        n["skipped"],
        serde_json::json!([{"worktree": "wt-a", "reason": "conflict"}]),
        "{n}"
    );
    assert_eq!(n["converged"], serde_json::json!([]), "{n}");
    assert_eq!(n["exit"], 1, "{n}");
}

/// N6: per spec strategy: one note per commit, each naming only its spec;
/// `converged` only on the last commit.
#[test]
fn n6_per_spec_commits_each_get_their_own_note() {
    let p = Project::new("n6");
    let wt = p.dir.join("wt-c");
    p.git(
        &p.main,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "wt-c"],
    );
    p.ok(
        &wt,
        "wter",
        &[
            "spec",
            "add",
            "--id",
            "s-wt",
            "--title",
            "Worktree work",
            "--claim",
        ],
    );
    fs::write(wt.join("c.txt"), "c from wt\n").unwrap();
    p.ok(
        &wt,
        "wter",
        &[
            "seal", "-s", "w", "--agent", "wter", "--spec", "s-wt", "--paths", "c.txt",
        ],
    );
    p.ok(
        &wt,
        "wter",
        &["spec", "done", "s-wt", "--agent", "wter", "-s", "w"],
    );
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "one");
    p.spec("s2", "Title two", "ag2", "b.txt", "b 5 by ag2", "two");
    let base = p.head();
    let out = p.writ(
        &p.main,
        "human",
        &["finish", "-y", "--strategy", "per-spec"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let range = format!("{base}..HEAD");
    let commits: Vec<String> = p
        .git(&p.main, &["rev-list", "--reverse", &range])
        .lines()
        .map(str::to_string)
        .collect();
    assert!(commits.len() >= 2, "{commits:?}: {}", text(&out));
    let mut seen: Vec<String> = Vec::new();
    for (i, c) in commits.iter().enumerate() {
        let n = p.note(c);
        assert_eq!(n["finish_commit"], c.as_str(), "{n}");
        let ids: Vec<String> = n["specs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_string())
            .collect();
        for id in &ids {
            assert!(!seen.contains(id), "{id} in two notes");
        }
        seen.extend(ids);
        let last = i + 1 == commits.len();
        if last {
            assert_eq!(n["converged"][0]["worktree"], "wt-c", "{n}");
        } else {
            assert_eq!(n["converged"], serde_json::json!([]), "{n}");
        }
    }
    for id in ["s1", "s2"] {
        assert!(seen.iter().any(|s| s == id), "{id} in no note: {seen:?}");
    }
}

/// N7: a commit whose full note would pass 64 KiB gets a note within the
/// cap, `truncated` naming what was dropped, the specs intact.
#[test]
fn n7_a_large_commit_note_is_capped_with_truncated_named() {
    let p = Project::new("n7");
    p.ok(
        &p.main,
        "ag1",
        &[
            "spec", "add", "--id", "big", "--title", "Big work", "--claim",
        ],
    );
    // 12 seals of 120 new files each: about 1,440 path entries.
    for s in 0..12 {
        let mut paths = Vec::new();
        for f in 0..120 {
            let rel = format!("d{s:02}/a-long-directory-name/file-{f:03}.txt");
            let abs = p.main.join(&rel);
            fs::create_dir_all(abs.parent().unwrap()).unwrap();
            fs::write(&abs, format!("{rel}\n")).unwrap();
            paths.push(rel);
        }
        let joined = paths.join(",");
        p.ok(
            &p.main,
            "ag1",
            &[
                "seal", "-s", "bulk", "--agent", "ag1", "--spec", "big", "--paths", &joined,
            ],
        );
    }
    p.ok(
        &p.main,
        "ag1",
        &["spec", "done", "big", "--agent", "ag1", "-s", "big"],
    );
    let out = p.writ(&p.main, "human", &["finish", "-y", "--no-check"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let raw = p.note_raw("HEAD").expect("a note");
    assert!(raw.len() <= CAP, "note is {} bytes", raw.len());
    let n: Value = serde_json::from_str(&raw).unwrap();
    let truncated: Vec<String> = n["truncated"]
        .as_array()
        .expect("truncated")
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect();
    assert!(truncated.iter().any(|t| t == "paths"), "{truncated:?}");
    // Paths became counts.
    let first = n["paths"]
        .as_object()
        .and_then(|m| m.values().next().cloned());
    assert!(first.is_some_and(|v| v.is_u64()), "paths not counts");
    assert_eq!(n["specs"][0]["id"], "big");
    assert_eq!(n["specs"][0]["title"], "Big work");
    assert_eq!(n["survival"]["verdict"], "green", "{}", n["survival"]);
}

/// N8: an amend keeps the note on the new HEAD when git is told to copy it
/// (env var, or the scratch repo's local config), with `finish_commit`
/// naming the old sha; without either the old sha keeps it and the new
/// HEAD has none, and writ behaves the same.
#[test]
fn n8_amend_moves_the_note_only_when_git_is_told_to() {
    // The env var.
    let p = Project::new("n8a");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    p.ok(&p.main, "human", &["finish", "-y"]);
    let old = p.head();
    let out = p.git_out(
        &p.main,
        &[
            "commit",
            "-q",
            "--amend",
            "--no-verify",
            "-m",
            "amended subject",
        ],
        &[("GIT_NOTES_REWRITE_REF", NOTES_REF)],
    );
    assert!(out.status.success(), "{}", text(&out));
    let new = p.head();
    assert_ne!(old, new);
    assert_eq!(p.note("HEAD")["finish_commit"], old.as_str());

    // The repo's local config value (never the user's global config: HOME
    // is the fixture's own).
    let p = Project::new("n8b");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    p.ok(&p.main, "human", &["finish", "-y"]);
    let old = p.head();
    p.git(
        &p.main,
        &["config", "--local", "notes.rewriteRef", NOTES_REF],
    );
    p.git(
        &p.main,
        &[
            "commit",
            "-q",
            "--amend",
            "--no-verify",
            "-m",
            "amended subject",
        ],
    );
    assert_eq!(p.note("HEAD")["finish_commit"], old.as_str());
    assert!(
        !p.dir.join("home/.gitconfig").exists()
            || !fs::read_to_string(p.dir.join("home/.gitconfig"))
                .unwrap()
                .contains("rewriteRef"),
        "global config touched"
    );

    // Neither: the old sha keeps its note, HEAD has none.
    let p = Project::new("n8c");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    p.ok(&p.main, "human", &["finish", "-y"]);
    let old = p.head();
    let doctor_before = p.writ(&p.main, "human", &["doctor"]).status.code();
    p.git(
        &p.main,
        &[
            "commit",
            "-q",
            "--amend",
            "--no-verify",
            "-m",
            "amended subject",
        ],
    );
    assert!(
        p.note_raw("HEAD").is_none(),
        "note copied without rewriteRef"
    );
    assert_eq!(p.note(&old)["finish_commit"], old.as_str());
    let doctor_after = p.writ(&p.main, "human", &["doctor"]).status.code();
    assert_eq!(doctor_before, doctor_after);
    // Writ never set the config value itself.
    let cfg = p.git_out(&p.main, &["config", "--get-all", "notes.rewriteRef"], &[]);
    assert!(!cfg.status.success(), "writ set notes.rewriteRef");
}

/// Status JSON without its timestamps.
fn strip_times(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|k, _| !k.contains("timestamp") && !k.ends_with("_at"));
            m.values_mut().for_each(strip_times);
        }
        Value::Array(a) => a.iter_mut().for_each(strip_times),
        _ => {}
    }
}

/// N9: writ reads nothing from the notes: deleting or editing
/// `refs/notes/writ` changes no output of status, doctor, the dry run or log.
#[test]
fn n9_writ_never_reads_its_notes_back() {
    let p = Project::new("n9");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    p.ok(&p.main, "human", &["finish", "-y"]);
    p.spec("s2", "Title two", "ag2", "b.txt", "b 5 by ag2", "two");
    let snapshot = |p: &Project| {
        let mut st: Value = serde_json::from_slice(
            &p.writ(&p.main, "human", &["status", "--format", "json"])
                .stdout,
        )
        .unwrap_or_default();
        strip_times(&mut st);
        let doctor = p.writ(&p.main, "human", &["doctor"]);
        let dry = p.writ(&p.main, "human", &["finish", "--dry-run"]);
        let log = p.writ(&p.main, "human", &["log", "--all", "--format", "json"]);
        (
            st,
            doctor.status.code(),
            String::from_utf8_lossy(&doctor.stdout).into_owned(),
            dry.status.code(),
            String::from_utf8_lossy(&dry.stdout).into_owned(),
            String::from_utf8_lossy(&log.stdout).into_owned(),
        )
    };
    let before = snapshot(&p);
    p.git(
        &p.main,
        &[
            "notes",
            "--ref=writ",
            "add",
            "-f",
            "-m",
            "{\"format\":99,\"specs\":[]}",
            "HEAD",
        ],
    );
    assert_eq!(snapshot(&p), before, "an edited note changed writ's output");
    p.git(&p.main, &["update-ref", "-d", NOTES_REF]);
    assert_eq!(
        snapshot(&p),
        before,
        "a deleted notes ref changed writ's output"
    );
}

/// N10: the note is compact JSON with sorted keys and exactly one trailing
/// newline (the byte-for-byte rebuild is the writer's core test).
#[test]
fn n10_the_note_is_compact_sorted_json_with_one_newline() {
    let p = Project::new("n10");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "done");
    p.spec("s2", "Title two", "ag2", "b.txt", "b 5 by ag2", "two");
    p.ok(&p.main, "human", &["finish", "-y"]);
    let raw = p.note_raw("HEAD").expect("a note");
    assert!(raw.ends_with('\n') && !raw.ends_with("\n\n"), "{raw:?}");
    let v: Value = serde_json::from_str(&raw).unwrap();
    // serde_json's map is sorted, so re-serialising compact gives the
    // canonical form; the note must already be it.
    assert_eq!(
        serde_json::to_string(&v).unwrap(),
        raw.trim_end_matches('\n')
    );
}

/// Finding 321: the commits on `refs/notes/writ` carry writ's own message,
/// "writ: note for <sha8>", never libgit2's default, and two finishes leave
/// a two commit chain whose notes both still read.
#[test]
fn f321_the_notes_commit_carries_writs_message() {
    let p = Project::new("f321");
    p.spec("s1", "Title one", "ag1", "a.txt", "a 5 by ag1", "one");
    p.ok(&p.main, "human", &["finish", "-y"]);
    let first = p.head();
    p.spec("s2", "Title two", "ag2", "b.txt", "b 5 by ag2", "two");
    p.ok(&p.main, "human", &["finish", "-y"]);
    let second = p.head();
    let log = p.git(&p.main, &["log", "--format=%s", NOTES_REF]);
    let subjects: Vec<&str> = log.lines().collect();
    assert_eq!(
        subjects,
        vec![
            format!("writ: note for {}", &second[..8]),
            format!("writ: note for {}", &first[..8]),
        ],
        "{log}"
    );
    let all = p.git(&p.main, &["log", "--all", "--format=%B"]);
    assert!(!all.contains("libgit2"), "{all}");
    assert_eq!(p.note(&first)["finish_commit"], first.as_str());
    assert_eq!(p.note(&second)["finish_commit"], second.as_str());
}
