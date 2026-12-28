#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Fixed, finding 304):
#   `writ finish` takes the commit identity the way git does: GIT_AUTHOR_NAME,
#   GIT_AUTHOR_EMAIL, GIT_COMMITTER_NAME and GIT_COMMITTER_EMAIL first, then
#   user.name and user.email from git config, then EMAIL for the address. With
#   no identity anywhere it fails, commits nothing, and its error names both
#   ways to set one.
#
# Each case is a fresh project: `writ init -y`, one spec that seals a.txt and
# is closed, then `writ finish -y` as a person. No system or global git config
# (GIT_CONFIG_NOSYSTEM=1, GIT_CONFIG_GLOBAL an empty file), and no identity in
# the environment unless the case sets one; fixture commits use `git -c`.
#   1 env identity only: finish commits, author and committer from the env
#   2 nothing anywhere: finish fails, HEAD unchanged, the error names
#     `git config user.name` and GIT_AUTHOR_NAME (git_identity_304.rs pins those two)
#   3 config only: finish commits with the config identity (guard)
#   4 env and config: the env wins, as with git
#   5 user.name in config, no user.email, EMAIL set: the address comes from EMAIL
#
# FAILS ON 0.4.7 (1/5: only the config guard, 3, passes; 0.4.7 reads git config
# only and its error names no environment variable). 5/5 on the 0.4.8 tree.
#
# Usage: finish_identity.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .finish_identity finish-identity "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 5
ENV_ID = {"GIT_AUTHOR_NAME": "Env Author", "GIT_AUTHOR_EMAIL": "author@example.invalid",
          "GIT_COMMITTER_NAME": "Env Committer", "GIT_COMMITTER_EMAIL": "committer@example.invalid"}

def chk(name, ok, detail=""):
    global fails, ran
    ran += 1
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:400]}]"))
    fails += 0 if ok else 1

def run(cwd, args, extra=None):
    e = {"HOME": str(HOME), "PATH": f"{Path(WRIT).parent}:/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
         "GIT_CONFIG_GLOBAL": str(HOME / "empty-gitconfig"), "TMPDIR": os.environ.get("TMPDIR", "/tmp")}
    e.update(extra or {})
    p = subprocess.run(args, cwd=cwd, env=e, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout + p.stderr

FIX = ["-c", "user.name=fixture", "-c", "user.email=fixture@localhost"]

def project(name, config=None):
    m = D / name; m.mkdir()
    run(m, ["git", "init", "-q", "-b", "main"])
    for k, v in (config or {}).items():
        run(m, ["git", "config", k, v])
    (m / "a.txt").write_text("one\n")
    run(m, ["git", *FIX, "add", "-A"]); run(m, ["git", *FIX, "commit", "-qm", "base"])
    rc, out = run(m, [WRIT, "init", "-y"]); assert rc == 0, out
    run(m, ["git", *FIX, "add", "-A"]); run(m, ["git", *FIX, "commit", "-qm", "init", "--no-verify"])
    run(m, [WRIT, "spec", "add", "--id", "s1", "--title", "s1", "--claim"], {"WRIT_AGENT_ID": "a1"})
    (m / "a.txt").write_text("one\ntwo\n")
    rc, out = run(m, [WRIT, "seal", "-s", "two", "--agent", "a1", "--spec", "s1", "--paths", "a.txt"], {"WRIT_AGENT_ID": "a1"})
    assert rc == 0, out
    rc, out = run(m, [WRIT, "spec", "done", "s1", "--agent", "a1", "-s", "done", "--no-seal"], {"WRIT_AGENT_ID": "a1"})
    assert rc == 0, out
    return m

def head(m): return run(m, ["git", "rev-parse", "HEAD"])[1].strip()
def who(m): return run(m, ["git", "log", "-1", "--format=%an <%ae>|%cn <%ce>"])[1].strip()

m = project("env-only"); h = head(m)
rc, out = run(m, [WRIT, "finish", "-y"], ENV_ID)
chk("1 env identity only, no config: finish commits as the env's author and committer",
    rc == 0 and head(m) != h and who(m) == "Env Author <author@example.invalid>|Env Committer <committer@example.invalid>",
    f"rc={rc} who={who(m)!r} {out[-300:]!r}")

m = project("none"); h = head(m)
rc, out = run(m, [WRIT, "finish", "-y"])
chk("2 no identity anywhere: finish fails, commits nothing, and its error names `git config user.name` and GIT_AUTHOR_NAME",
    rc != 0 and head(m) == h and "git config user.name" in out and "GIT_AUTHOR_NAME" in out, f"rc={rc} {out[-400:]!r}")

m = project("config-only", {"user.name": "Config Person", "user.email": "config@example.invalid"}); h = head(m)
rc, out = run(m, [WRIT, "finish", "-y"])
chk("3 guard: config only, finish commits as the config identity",
    rc == 0 and head(m) != h and who(m) == "Config Person <config@example.invalid>|Config Person <config@example.invalid>",
    f"rc={rc} who={who(m)!r} {out[-300:]!r}")

m = project("both", {"user.name": "Config Person", "user.email": "config@example.invalid"}); h = head(m)
rc, out = run(m, [WRIT, "finish", "-y"], ENV_ID)
chk("4 env and config: the env identity wins, as with git",
    rc == 0 and who(m) == "Env Author <author@example.invalid>|Env Committer <committer@example.invalid>",
    f"rc={rc} who={who(m)!r} {out[-300:]!r}")

m = project("email", {"user.name": "Config Person"}); h = head(m)
rc, out = run(m, [WRIT, "finish", "-y"], {"EMAIL": "fallback@example.invalid"})
chk("5 user.name in config, no user.email, EMAIL set: the address comes from EMAIL",
    rc == 0 and who(m) == "Config Person <fallback@example.invalid>|Config Person <fallback@example.invalid>",
    f"rc={rc} who={who(m)!r} {out[-300:]!r}")

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
