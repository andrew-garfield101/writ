#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Added, first entry; findings 267, 268):
#   "`writ init` inside a worktree exits 1, writes nothing and names the main
#    checkout's store (or, when main has none, says to run `writ init` there)."
#
# A project with writ in its main checkout and two git worktrees, a sibling
# (`git worktree add ../wt-sib`) and Claude Code's layout (`.claude/worktrees/cc`).
# `writ init -y` runs inside each, and once from a subdirectory of the sibling.
# Each must exit 1, name main's store (`<main>/.writ`), leave the worktree's
# files exactly as git sees them (status --porcelain --ignored
# --untracked-files=all), and leave main's store byte for byte as it was. A
# second project has no writ in main: init in its worktree exits 1, names the
# main checkout with "run `writ init` in <main>", and creates no store anywhere.
# Guard: `writ init -y` in a plain main checkout still works. From Amis's
# review: `writ install` refuses the same way, and WRIT_DIR pointing at
# main's store does not let init through (the worktree's .git file decides).
# `writ uninit` in a worktree is out of item 1's scope and not pinned.
#
# Strings: worktree_267.rs (init_inside_a_worktree_refuses_a_second_store_and_names_mains)
# pins only main's store path; the no-store sentence is the error text in
# writ-core (WritError::WorktreeWithoutStore), quoted only up to the path.
#
# FAILS ON 0.4.7 (3/13; checks 4, 8 and 11 pass): 0.4.7 has no worktree rule,
# so init in a worktree exits 0 and makes a second store there. Main's store
# is untouched either way. 13/13 on the 0.4.8 tree (main b376796).
#
# Usage: worktree_init_refuses.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_init_refuses worktree-init-refuses "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import hashlib, os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir()
fails = ran = 0
DECLARED = 13

def chk(name, ok, detail=""):
    global fails, ran
    ran += 1
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:300]}]"))
    fails += 0 if ok else 1

def env():
    return {"HOME": str(HOME), "PATH": f"{Path(WRIT).parent}:/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1"}

def sh(cwd, *args):
    p = subprocess.run(list(args), cwd=cwd, env=env(), capture_output=True, text=True,
                       stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout + p.stderr

def git(cwd, *args):
    return sh(cwd, "git", *args)[1]

def tree_state(d):
    return git(d, "status", "--porcelain", "--ignored", "--untracked-files=all")

def store_digest(store):
    h = hashlib.sha256()
    for p in sorted(store.rglob("*")):
        if p.is_file():
            h.update(str(p.relative_to(store)).encode()); h.update(p.read_bytes())
    return h.hexdigest()

def stores():
    return sorted(str(p.relative_to(D)) for p in D.rglob(".writ") if p.is_dir() and "home" not in p.parts)

def project(name, with_writ):
    m = D / name / "main"; m.mkdir(parents=True)
    git(m, "init", "-q", "-b", "main")
    git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
    (m / "a.txt").write_text("".join(f"line {i}\n" for i in range(1, 6)))
    git(m, "add", "-A"); git(m, "commit", "-qm", "base")
    if with_writ:
        rc, out = sh(m, WRIT, "init", "-y")
        assert rc == 0, out
        git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
    git(m, "worktree", "add", "-q", "../wt-sib", "-b", "wt-sib")
    git(m, "worktree", "add", "-q", ".claude/worktrees/cc", "-b", "worktree-cc")
    return m, D / name / "wt-sib", m / ".claude/worktrees/cc"

M, SIB, CC = project("p1", True)
STORE = M / ".writ"
n = 1
for label, wt in (("sibling", SIB), ("Claude Code layout", CC)):
    before, digest = tree_state(wt), store_digest(STORE)
    rc, out = sh(wt, WRIT, "init", "-y")
    chk(f"{n} {label}: init -y exits 1", rc == 1, f"rc={rc} {out!r}")
    chk(f"{n+1} {label}: the message names main's store {STORE}", str(STORE) in out, out)
    chk(f"{n+2} {label}: the worktree is unchanged and has no .writ/",
        tree_state(wt) == before and not (wt / ".writ").exists(),
        f"before={before!r} after={tree_state(wt)!r}")
    chk(f"{n+3} {label}: main's store is byte for byte unchanged", store_digest(STORE) == digest)
    n += 4

sub = SIB / "deep" / "er"; sub.mkdir(parents=True)
rc, out = sh(sub, WRIT, "init", "-y")
chk("9 from a subdirectory of the sibling: exits 1 and names main's store, no .writ/ made",
    rc == 1 and str(STORE) in out and not (sub / ".writ").exists() and not (SIB / ".writ").exists(),
    f"rc={rc} {out!r}")

before = tree_state(SIB)
rc, out = sh(SIB, WRIT, "install")
chk("12 `writ install` (deprecated alias; it takes no -y) in the sibling: same refusal, exits 1, worktree unchanged (Amis's review)",
    rc == 1 and str(STORE) in out and tree_state(SIB) == before and not (SIB / ".writ").exists(), f"rc={rc} {out!r}")

before = tree_state(SIB)
p = subprocess.run([WRIT, "init", "-y"], cwd=SIB, env={**env(), "WRIT_DIR": str(STORE)},
                   capture_output=True, text=True, stdin=subprocess.DEVNULL)
out = p.stdout + p.stderr
chk("13 with WRIT_DIR set to main's store, init inside the worktree still refuses (decided by its .git file)",
    p.returncode == 1 and str(STORE) in out and tree_state(SIB) == before and not (SIB / ".writ").exists(),
    f"rc={p.returncode} {out!r}")

M2, SIB2, _ = project("p2", False)
rc, out = sh(SIB2, WRIT, "init", "-y")
chk("10 main without writ: init in its worktree exits 1, says run `writ init` in the main checkout, makes no store",
    rc == 1 and f"run `writ init` in {M2}" in out and not (SIB2 / ".writ").exists() and not (M2 / ".writ").exists(),
    f"rc={rc} {out!r}")

g = D / "plain"; g.mkdir()
git(g, "init", "-q", "-b", "main"); (g / "x.txt").write_text("x\n")
git(g, "add", "-A"); git(g, "-c", "user.name=t", "-c", "user.email=t@localhost", "commit", "-qm", "b")
rc, out = sh(g, WRIT, "init", "-y")
chk("11 guard: init -y in a plain checkout still works", rc == 0 and (g / ".writ").is_dir(), f"rc={rc} {out[-200:]!r}")

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
