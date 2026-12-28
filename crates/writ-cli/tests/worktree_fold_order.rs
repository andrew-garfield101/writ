//! Sprint 12 item 2 slice 2 (3): the order finish folds git worktrees in,
//! and the dry run (finding 303). Two worktrees change the same line of a
//! file (each conflicts with the other, neither with main): the one with
//! more seals folds first whatever the names, the other is skipped, and the
//! dry run names the same skip.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

struct Project {
    dir: PathBuf,
    main: PathBuf,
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
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("writ-wfo-{tag}-{}-{nanos}", std::process::id()));
        let main = dir.join("main");
        fs::create_dir_all(&main).unwrap();
        fs::create_dir_all(dir.join("home")).unwrap();
        let p = Self { dir, main };
        p.git(&p.main, &["init", "-q", "-b", "main"]);
        p.git(&p.main, &["config", "user.name", "t"]);
        p.git(&p.main, &["config", "user.email", "t@example.invalid"]);
        fs::write(p.main.join("a.txt"), lines("a")).unwrap();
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
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .env_remove("WRIT_FORMAT")
            .env_remove("WRIT_DIR")
            .env_remove("WRIT_BIN")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
    }

    fn git(&self, cwd: &Path, args: &[&str]) {
        let mut c = Command::new("git");
        c.args(args).current_dir(cwd);
        self.env(&mut c);
        let out = c.output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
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

    /// A sibling worktree `name` whose spec changes a.txt line 5 to `with`,
    /// in `seals` seals, and is done.
    fn worktree(&self, name: &str, with: &str, seals: usize) {
        let wt = self.dir.join(name);
        self.git(
            &self.main,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", name],
        );
        let spec = format!("s-{name}");
        self.ok(
            &wt,
            name,
            &["spec", "add", "--id", &spec, "--title", &spec, "--claim"],
        );
        for i in 0..seals {
            let mut t = lines("a").replace("a 5\n", &format!("{with}\n"));
            if i + 1 < seals {
                t = t.replace("a 9\n", &format!("a 9 draft {i}\n"));
            }
            fs::write(wt.join("a.txt"), t).unwrap();
            self.ok(
                &wt,
                name,
                &[
                    "seal", "-s", "work", "--agent", name, "--spec", &spec, "--paths", "a.txt",
                ],
            );
        }
        self.ok(
            &wt,
            name,
            &["spec", "done", &spec, "--agent", name, "-s", "done"],
        );
    }

    fn finish(&self, dry: bool) -> Output {
        let args: &[&str] = if dry {
            &["finish", "--dry-run"]
        } else {
            &["finish", "-y"]
        };
        self.writ(&self.main, "human", args)
    }
}

fn skipped(o: &Output) -> Vec<String> {
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            l.strip_prefix("✗ worktree ")
                .map(|r| r.split(' ').next().unwrap_or("").to_string())
        })
        .collect()
}

fn folded(o: &Output) -> Vec<String> {
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            l.strip_prefix("✓ worktree ")
                .or_else(|| {
                    l.split(" from worktree ")
                        .nth(1)
                        .filter(|_| l.starts_with("→ would commit"))
                })
                .map(|r| r.split(' ').next().unwrap_or("").to_string())
        })
        .collect()
}

/// O2: the worktree with more seals folds first whatever the names; O3: the
/// dry run names the same converged and skipped worktrees as the finish.
#[test]
fn o2_o3_more_seals_fold_first_whatever_the_names_and_the_dry_run_agrees() {
    for (first, second) in [("aa", "zz"), ("zz", "aa")] {
        let p = Project::new(first);
        // `first` has two seals, `second` one; both change line 5.
        p.worktree(first, &format!("a 5 from {first}"), 2);
        p.worktree(second, &format!("a 5 from {second}"), 1);
        let dry = p.finish(true);
        let real = p.finish(false);
        assert_eq!(real.status.code(), Some(1), "{}", text(&real));
        assert_eq!(folded(&real), vec![first.to_string()], "{}", text(&real));
        assert_eq!(skipped(&real), vec![second.to_string()], "{}", text(&real));
        assert_eq!(dry.status.code(), Some(1), "{}", text(&dry));
        assert_eq!(
            (folded(&dry), skipped(&dry)),
            (folded(&real), skipped(&real)),
            "O3: the dry run names the same worktrees\n--- dry\n{}\n--- finish\n{}",
            text(&dry),
            text(&real)
        );
        let head = {
            let mut c = Command::new("git");
            c.args(["show", "HEAD:a.txt"]).current_dir(&p.main);
            p.env(&mut c);
            String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned()
        };
        assert!(head.contains(&format!("a 5 from {first}\n")), "{head}");
    }
}

/// S1 to S4 (slice 2 (4)): `writ show` and `writ log --all` print a
/// converge seal's inputs and a worktree seal's origin readably; a plain
/// seal prints neither.
#[test]
fn s1_to_s4_show_and_log_print_the_worktree_record() {
    let p = Project::new("show");
    p.worktree("wa", "a 5 from wa", 1);
    // A plain seal in main.
    fs::write(p.main.join("m.txt"), "main\n").unwrap();
    p.ok(
        &p.main,
        "m",
        &["spec", "add", "--id", "sm", "--title", "sm", "--claim"],
    );
    p.ok(
        &p.main,
        "m",
        &[
            "seal", "-s", "main", "--agent", "m", "--spec", "sm", "--paths", "m.txt",
        ],
    );
    let out = p.finish(false);
    assert!(out.status.success(), "{}", text(&out));
    let log: serde_json::Value = serde_json::from_slice(
        &p.writ(&p.main, "human", &["log", "--all", "--format", "json"])
            .stdout,
    )
    .unwrap();
    let seals = log.as_array().unwrap();
    let find = |pred: &dyn Fn(&serde_json::Value) -> bool| {
        seals
            .iter()
            .find(|s| pred(s))
            .map(|s| s["id"].as_str().unwrap().to_string())
            .unwrap()
    };
    let conv = find(&|s| !s["converged_from"].is_null());
    let made = find(&|s| !s["origin"].is_null());
    let plain = find(&|s| s["spec_id"] == "sm");
    let show = |id: &str| text(&p.writ(&p.main, "human", &["show", id]));
    let c = show(&conv);
    assert!(
        c.contains(&format!("converged: worktree wa (branch wa), base "))
            && c.contains(&format!(", from seal {}", &made[..12])),
        "S1: {c}"
    );
    let m = show(&made);
    assert!(
        m.contains("made in: worktree wa (branch wa) at commit "),
        "S2: {m}"
    );
    let all = text(&p.writ(&p.main, "human", &["log", "--all"]));
    assert!(
        all.contains("converged: worktree wa (branch wa), base ")
            && all.contains("made in: worktree wa (branch wa) at commit "),
        "S3: {all}"
    );
    let pl = show(&plain);
    assert!(
        !pl.contains("converged:") && !pl.contains("made in:"),
        "S4: {pl}"
    );
}
