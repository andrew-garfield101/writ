#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Added fourth entry; Haris's slice 2 (4)):
#   "`writ show` and `writ log --all` print where a seal made in a git
#    worktree came from ("made in: worktree wt-x (branch wt-x) at commit
#    3f2a…") and what a converge seal joined ("converged: worktree wt-x
#    (branch wt-x), base 9c41…, from seal 5d02… into main seal 3dfd…")."
#
# main with a.txt; a sibling worktree wa (branch wa) whose spec changes line
# 5, is done, and folds; a Claude Code layout worktree cc (branch
# worktree-cc) with one seal; a plain seal in main. Then:
#   1 `show <converge seal>`: "converged: worktree wa (branch wa), base
#     <wa's fork commit, 12>, from seal <wa's seal, 12> into main seal "
#   2 `show <wa's seal>`: "made in: worktree wa (branch wa) at commit <wa's
#     HEAD when it sealed, 12>"
#   3 `log --all` prints both lines
#   4 the converge seal is the agent "convergence" with no spec
#   5 `show <cc's seal>`: "made in: worktree cc (branch worktree-cc) at commit "
#   6 a plain seal prints neither line (S4)
#
# Strings: worktree_fold_order.rs S1 to S4 pins "converged: worktree wa
# (branch wa), base ", ", from seal <12>" and "made in: worktree wa (branch
# wa) at commit "; the hashes after them and " into main seal " are the
# CHANGELOG's form, checked against the store.
#
# FAILS ON 0.4.7 (0/6, fixture: no seal inside a worktree there). 6/6 on the
# 0.4.8 tree (main b53ef01 plus slice 2).
#
# Usage: worktree_show_log.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_show_log worktree-show-log "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import json, os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 6

def chk(name, ok, detail=""):
    global fails, ran
    ran += 1
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:500]}]"))
    fails += 0 if ok else 1

def fixture_failed(kind, value, tb):
    print(f"FAIL fixture: {str(value).strip()[:300]}")
    print(f"{ran - fails}/{DECLARED}  ({ran} ran)")
    sys.exit(1)
sys.excepthook = fixture_failed

def run(cwd, args, agent=None):
    e = {"HOME": str(HOME), "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
         "GIT_CONFIG_GLOBAL": str(HOME / "empty-gitconfig"), "TMPDIR": os.environ.get("TMPDIR", "/tmp")}
    if agent: e["WRIT_AGENT_ID"] = agent
    p = subprocess.run(args, cwd=cwd, env=e, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout, p.stderr

def git(cwd, *a): return run(cwd, ["git", *a])[1].strip()
def ok(cwd, *a, agent=None):
    rc, o, e = run(cwd, [WRIT, *a], agent); assert rc == 0, f"writ {' '.join(a)} in {cwd.name}: {o}{e}"
    return o

def lines10(edits=()):
    d = dict(edits); return "".join(f"{d.get(i, f'a {i}')}\n" for i in range(1, 11))

m = D / "main"; m.mkdir()
git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
(m / "a.txt").write_text(lines10()); git(m, "add", "-A"); git(m, "commit", "-qm", "base")
ok(m, "init", "-y"); git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
git(m, "worktree", "add", "-q", "-b", "wa", "../wa"); wa = D / "wa"
git(m, "worktree", "add", "-q", "-b", "worktree-cc", ".claude/worktrees/cc", "HEAD"); cc = m / ".claude/worktrees/cc"
wa_head = git(wa, "rev-parse", "HEAD"); cc_head = git(cc, "rev-parse", "HEAD")

ok(wa, "spec", "add", "--id", "s-wa", "--title", "s-wa", "--claim", agent="wa")
(wa / "a.txt").write_text(lines10([(5, "a 5 from wa")]))
ok(wa, "seal", "-s", "wa work", "--agent", "wa", "--spec", "s-wa", "--paths", "a.txt", agent="wa")
ok(wa, "spec", "done", "s-wa", "--agent", "wa", "-s", "done", "--no-seal", agent="wa")
ok(cc, "spec", "add", "--id", "s-cc", "--title", "s-cc", "--claim", agent="cc")
(cc / "c.txt").write_text("from cc\n")
ok(cc, "seal", "-s", "cc work", "--agent", "cc", "--spec", "s-cc", "--paths", "c.txt", agent="cc")
ok(m, "spec", "add", "--id", "sm", "--title", "sm", "--claim", agent="m")
(m / "m.txt").write_text("main\n")
ok(m, "seal", "-s", "main", "--agent", "m", "--spec", "sm", "--paths", "m.txt", agent="m")
rc, o, e = run(m, [WRIT, "finish", "-y"]); assert rc in (0, 1), o + e   # cc's open spec keeps it out; wa folds

seals = json.loads(ok(m, "log", "--all", "--format", "json", "--limit", "500"))
conv = next((s for s in seals if s.get("converged_from")), {})
made = next((s for s in seals if s.get("spec_id") == "s-wa"), {})
ccs = next((s for s in seals if s.get("spec_id") == "s-cc"), {})
plain = next((s for s in seals if s.get("spec_id") == "sm"), {})

c = ok(m, "show", conv.get("id", "none")[:12]) if conv else ""
chk("1 show <converge seal>: 'converged: worktree wa (branch wa), base <fork commit>, from seal <wa's seal> into main seal '",
    f"converged: worktree wa (branch wa), base {wa_head[:12]}, from seal {made.get('id', '')[:12]} into main seal " in c, c)
s = ok(m, "show", made.get("id", "none")[:12]) if made else ""
chk("2 show <wa's seal>: 'made in: worktree wa (branch wa) at commit <wa's HEAD when it sealed>'",
    f"made in: worktree wa (branch wa) at commit {wa_head[:12]}" in s, s)
lg = ok(m, "log", "--all")
chk("3 log --all prints both lines", "converged: worktree wa (branch wa), base " in lg
    and "made in: worktree wa (branch wa) at commit " in lg, lg[:600])
chk("4 the converge seal is the agent 'convergence' with no spec",
    conv.get("agent", {}).get("id") == "convergence" and not conv.get("spec_id"), conv)
s = ok(m, "show", ccs.get("id", "none")[:12]) if ccs else ""
chk("5 show <cc's seal>: 'made in: worktree cc (branch worktree-cc) at commit <cc's HEAD>'",
    f"made in: worktree cc (branch worktree-cc) at commit {cc_head[:12]}" in s, s)
s = ok(m, "show", plain.get("id", "none")[:12]) if plain else "missing"
chk("6 a plain seal in main prints neither line", plain and "converged:" not in s and "made in:" not in s, s)

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
