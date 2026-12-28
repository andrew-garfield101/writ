//! Finding 304: `writ finish` read the git identity only from git config and
//! failed "git user not configured" when GIT_AUTHOR_NAME, GIT_AUTHOR_EMAIL,
//! GIT_COMMITTER_NAME and GIT_COMMITTER_EMAIL were set, which plain
//! `git commit` accepts. Finish accepts what git accepts (the environment,
//! then config), and the error names both ways to fix it.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

struct Project {
    dir: PathBuf,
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

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Env Author"),
    ("GIT_AUTHOR_EMAIL", "author@example.invalid"),
    ("GIT_COMMITTER_NAME", "Env Committer"),
    ("GIT_COMMITTER_EMAIL", "committer@example.invalid"),
];

impl Project {
    /// A repository with no git identity in any config file, one done spec.
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("writ-g304-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(dir.join("home")).unwrap();
        let p = Self { dir };
        p.run("git", &["init", "-q", "-b", "main"], true);
        fs::write(p.dir.join("a.txt"), "one\n").unwrap();
        p.run("git", &["add", "-A"], true);
        p.run("git", &["commit", "-q", "-m", "base"], true);
        p.ok(&["init", "-y", "--bare"], true);
        p.run("git", &["add", "-A"], true);
        p.run("git", &["commit", "-q", "--no-verify", "-m", "init"], true);
        fs::write(p.dir.join("a.txt"), "one\ntwo\n").unwrap();
        p.ok(
            &["spec", "add", "--id", "s1", "--title", "s1", "--claim"],
            true,
        );
        p.ok(
            &[
                "seal", "-s", "w", "--agent", "a", "--spec", "s1", "--paths", "a.txt",
            ],
            true,
        );
        p.ok(&["spec", "done", "s1", "--agent", "a", "-s", "done"], true);
        p
    }

    fn cmd(&self, prog: &str, args: &[&str], with_env_identity: bool) -> Command {
        let mut c = Command::new(prog);
        c.args(args)
            .current_dir(&self.dir)
            .env("HOME", self.dir.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.dir.join("home/no-gitconfig"))
            .env("WRIT_AGENT_ID", "a")
            .env_remove("EMAIL")
            .env_remove("WRIT_FORMAT")
            .env_remove("WRIT_DIR")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::null());
        for (k, v) in IDENTITY {
            if with_env_identity {
                c.env(k, v);
            } else {
                c.env_remove(k);
            }
        }
        c
    }

    fn run(&self, prog: &str, args: &[&str], env: bool) -> Output {
        let out = self.cmd(prog, args, env).output().unwrap();
        assert!(out.status.success(), "{prog} {args:?}: {}", text(&out));
        out
    }

    fn writ(&self, args: &[&str], env: bool) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_writ"), args, env)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str], env: bool) -> String {
        let out = self.writ(args, env);
        assert!(out.status.success(), "writ {args:?}:\n{}", text(&out));
        text(&out)
    }
}

#[test]
fn f304_finish_commits_with_the_identity_from_the_environment() {
    let p = Project::new("env");
    let out = p.writ(&["finish", "-y"], true);
    assert!(out.status.success(), "304: {}", text(&out));
    let who = String::from_utf8(
        p.run("git", &["log", "-1", "--format=%an <%ae>|%cn <%ce>"], true)
            .stdout,
    )
    .unwrap();
    assert_eq!(
        who.trim(),
        "Env Author <author@example.invalid>|Env Committer <committer@example.invalid>"
    );
}

#[test]
fn f304_with_no_identity_anywhere_the_error_names_both_fixes() {
    let p = Project::new("none");
    let out = p.writ(&["finish", "-y"], false);
    assert!(!out.status.success());
    let t = text(&out);
    assert!(
        t.contains("git config user.name") && t.contains("GIT_AUTHOR_NAME"),
        "304: the error names both ways to fix it:\n{t}"
    );
}
