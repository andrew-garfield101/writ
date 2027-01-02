#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Added third entry; Haris's slice 2):
#   "After a `writ finish` that skipped a git worktree, `writ doctor` reports
#    it as a `worktree_unconverged` finding carrying the skip line, which says
#    what clears it, and its next action is that line rather than another
#    finish that would skip the worktree again; the done specs waiting in a
#    skipped worktree are no longer counted as waiting for `writ finish`. A
#    worktree skipped because a spec there is still claimed by a running agent
#    is an info line instead ... The finding goes when a finish folds the
#    worktree, when the worktree is removed, or when none of its specs is done
#    and uncommitted."
#
# Each case is a fresh project: main with a.txt (ten lines), `writ init -y`, a
# sibling worktree wt-x whose spec sx changes a.txt line 3 and is done there,
# and main's spec sm changing the same line, done; `writ finish` skips wt-x.
#   1 doctor exits 1 with one worktree_unconverged finding: the skip line
#     ("worktree wt-x (../wt-x) not converged: changed in main ... take main's
#     a.txt line 3 into your copy and seal it with `writ seal --spec sx --paths
#     a.txt`, then finish again (finish
#     skipped it at ..."), paths [a.txt], no fix command (D1)
#   2 its next action is that line (D2)
#   3 cleared by a finish that folds it: wt-x reopens sx, takes main's line,
#     seals, closes; finish exits 0; no finding (D3)
#   4 cleared by removing the worktree, before any finish (D4)
#   5 cleared when wt-x's spec is no longer done (reopened)
#   6 a live skip (open spec claimed by a running holder) is an info line,
#     not a finding (D6)
#   7 with a skipped worktree and a new done spec in main, the next action
#     counts main's spec only (D6)
#   8 guard: a project with no worktree has no such finding, doctor exits 0
#  11 320/323: a worktree made before the generated files were committed, with
#     one tracked edit and one new file: red worktree_unsealed, not for any agent,
#     naming the worktree, "2 unsealed change(s)" and .claude/settings.json only
#  12 323: its printed fix runs (exit 0) and the worktree then has the settings
#   9 a second skipping finish rewrites the record: one finding, a newer time
#  10 `writ status` carries the skip line in its doctor section (layout is
#     Amis's 301/302 and not pinned)
#
# Strings: worktree_fold.rs D1 to D6 (Haris) pins the message start, the fix
# sentence, "(finish skipped it at ", the info line start and the next action
# sentence used here.
#
# FAILS ON 0.4.7 (0/12, fixture: `spec done` inside a worktree is "not a writ
# repository" there). 12/12 on the 0.4.8 tree (main b53ef01 plus slice 2).
#
# Usage: worktree_doctor.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_doctor worktree-doctor "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import json, os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 12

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

def git(cwd, *a): return run(cwd, ["git", *a])[1]
def w(cwd, *a, agent=None): return run(cwd, [WRIT, *a], agent)

def ok(cwd, *a, agent=None):
    rc, o, e = w(cwd, *a, agent=agent); assert rc == 0, f"writ {' '.join(a)} in {cwd.name}: {o}{e}"
    return o

def lines10(edits=()):
    d = dict(edits); return "".join(f"{d.get(i, f'a {i}')}\n" for i in range(1, 11))

def doctor(m):
    rc, o, e = w(m, "doctor", "--format", "json")
    try: return rc, json.loads(o)
    except ValueError: return rc, {"raw": o + e}

def unconverged(r): return [f for f in r.get("findings", []) if f.get("check") == "worktree_unconverged"]

def spec_done(cwd, agent, spec, rel, content, new=True):
    if new: ok(cwd, "spec", "add", "--id", spec, "--title", spec, "--claim", agent=agent)
    (cwd / rel).write_text(content)
    ok(cwd, "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", rel, agent=agent)
    ok(cwd, "spec", "done", spec, "--agent", agent, "-s", "done", "--no-seal", agent=agent)

def skipped(name):
    """main + wt-x, both change a.txt line 3, finish skips wt-x."""
    m = D / name / "main"; m.mkdir(parents=True)
    git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
    (m / "a.txt").write_text(lines10()); git(m, "add", "-A"); git(m, "commit", "-qm", "base")
    ok(m, "init", "-y"); git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
    git(m, "worktree", "add", "-q", "-b", "wt-x", "../wt-x"); x = m.parent / "wt-x"
    spec_done(x, "ax", "sx", "a.txt", lines10([(3, "a 3 from wt-x")]))
    spec_done(m, "am", "sm", "a.txt", lines10([(3, "a 3 from main")]))
    rc, o, e = w(m, "finish", "-y"); assert rc == 1, f"fixture: finish should skip wt-x: {o}{e}"
    return m, x

# --- 1, 2, 3: the finding, the next action, cleared by a fold ----------------------------
m, x = skipped("fold")
rc, r = doctor(m); u = unconverged(r)
msg = u[0]["message"] if len(u) == 1 else ""
chk("1 doctor exits 1 with one worktree_unconverged finding carrying the skip line, paths [a.txt], no fix command",
    rc == 1 and len(u) == 1 and msg.startswith("worktree wt-x (../wt-x) not converged: changed in main")
    and "take main's a.txt line 3 into your copy and seal it with `writ seal --spec sx --paths a.txt`, then finish again" in msg
    and "(finish skipped it at " in msg and u[0].get("paths") == ["a.txt"] and u[0].get("fix_command") is None,
    f"rc={rc} {u or r}")
chk("2 the next action is that line, not another finish", r.get("next_action") == msg and msg != "", r.get("next_action"))
ok(x, "spec", "reopen", "sx", agent="ax"); ok(x, "spec", "claim", "sx", agent="ax")
spec_done(x, "ax", "sx", "a.txt", lines10([(3, "a 3 from main")]), new=False)
rc_f, o_f, e_f = w(m, "finish", "-y")
rc, r = doctor(m)
chk("3 cleared by a finish that folds it: wt-x takes main's line, seals, closes; finish exits 0; no finding",
    rc_f == 0 and not unconverged(r), f"finish rc={rc_f} {o_f[-300:]}{e_f} findings={unconverged(r)}")

# --- 4: cleared by removing the worktree --------------------------------------------------
m, x = skipped("removed")
had = len(unconverged(doctor(m)[1]))
git(m, "worktree", "remove", "--force", str(x))
chk("4 cleared by removing the worktree, before any finish", had == 1 and not unconverged(doctor(m)[1]),
    f"before={had} after={unconverged(doctor(m)[1])}")

# --- 5: cleared when the worktree's spec is no longer done ----------------------------------
m, x = skipped("reopened")
had = len(unconverged(doctor(m)[1]))
ok(x, "spec", "reopen", "sx", agent="ax")
chk("5 cleared when none of the worktree's specs is done and uncommitted (sx reopened)",
    had == 1 and not unconverged(doctor(m)[1]), f"before={had} after={unconverged(doctor(m)[1])}")

# --- 6, 7: a live skip is info; held specs do not wait for finish -----------------------------
m = D / "live" / "main"; m.mkdir(parents=True)
git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
(m / "a.txt").write_text(lines10()); git(m, "add", "-A"); git(m, "commit", "-qm", "base")
ok(m, "init", "-y"); git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
git(m, "worktree", "add", "-q", "-b", "wt-l", "../wt-l"); lv = m.parent / "wt-l"
spec_done(lv, "al", "sl", "a.txt", lines10([(8, "a 8 from wt-l")]))
ok(lv, "spec", "add", "--id", "open-l", "--title", "still working", "--claim", agent="holder")  # this script runs
rc, o, e = w(m, "finish", "-y")
rc_d, r = doctor(m)
info = r.get("info", [])
chk("6 a live skip is an info line ('worktree wt-l (../wt-l) is live: spec 'open-l''), not a finding",
    rc == 1 and not unconverged(r) and any(l.startswith("worktree wt-l (../wt-l) is live: spec 'open-l'") for l in info),
    f"finish rc={rc} findings={unconverged(r)} info={info}")
(m / "g.txt").write_text("main work\n")
ok(m, "spec", "add", "--id", "sm2", "--title", "sm2", "--claim", agent="am")
ok(m, "seal", "-s", "g", "--agent", "am", "--spec", "sm2", "--paths", "g.txt", agent="am")
ok(m, "spec", "done", "sm2", "--agent", "am", "-s", "done", "--no-seal", agent="am")
rc_d, r = doctor(m)
chk("7 the next action counts main's done spec only, not the one held in the skipped worktree",
    r.get("next_action") == "a human runs `writ finish`: 1 completed spec(s) wait to be committed (sm2)",
    r.get("next_action"))

# --- 9, 10 (Haris's review): a second skip rewrites the record; status carries it --------
import re, time
m, x = skipped("again")
first = (unconverged(doctor(m)[1]) or [{}])[0].get("message", "")
at = lambda msg: (re.search(r"\(finish skipped it at ([^)]*)\)", msg) or [None, ""])[1]
t0 = at(first)
while time.strftime("%Y-%m-%d %H:%M", time.gmtime()) in t0:   # the stamp has minute resolution
    time.sleep(2)
rc, o, e = w(m, "finish", "-y")
u = unconverged(doctor(m)[1])
chk("9 a second finish that skips wt-x again leaves exactly one finding, and its 'finish skipped it at' time moves",
    rc == 1 and len(u) == 1 and t0 and at(u[0]["message"]) and at(u[0]["message"]) != t0,
    f"rc={rc} first={t0!r} now={[at(f['message']) for f in u]}")
rc, o, e = w(m, "status", "--format", "json")
chk("10 `writ status` carries the skip line in its doctor section (D2, status half; layout not pinned)",
    rc == 0 and "worktree wt-x (../wt-x) not converged: changed in main" in o, f"rc={rc} {o[:400]!r}")

# --- 11, 12 (320, 323): a worktree made before the generated files were committed -------
u = D / "unsealed" / "main"; u.mkdir(parents=True)
git(u, "init", "-q", "-b", "main"); git(u, "config", "user.name", "t"); git(u, "config", "user.email", "t@localhost")
(u / "a.txt").write_text(lines10()); git(u, "add", "-A"); git(u, "commit", "-qm", "base")
ok(u, "init", "-y")                                   # generated files left uncommitted
git(u, "worktree", "add", "-q", "../wt", "-b", "b"); uw = u.parent / "wt"
assert not (uw / ".claude/settings.json").exists(), "fixture: generated files are not in the worktree"
(uw / "a.txt").write_text(lines10([(4, "a 4 edited in wt")])); (uw / "new.txt").write_text("new in wt\n")
rc, r = doctor(u)
found = [f for f in r.get("findings", []) if f.get("check") == "worktree_unsealed"]
x = found[0] if len(found) == 1 else {}
msg = x.get("message", "")
other_claude = [m_.start() for m_ in __import__("re").finditer(r"\.claude/", msg) if not msg[m_.start():].startswith(".claude/settings.json")]
chk("11 320/323: doctor is red with one worktree_unsealed finding, not for any agent, naming the worktree, '2 unsealed change(s)' and .claude/settings.json and no other .claude/ path",
    rc == 1 and x.get("severity") == "red" and x.get("anyone_may_fix") is False and "wt" in msg
    and "2 unsealed change(s)" in msg and ".claude/settings.json" in msg and not other_claude,
    f"rc={rc} {found or r.get('findings')}")
fix = x.get("fix_command") or ""
p_ = subprocess.run(["sh", "-c", fix], cwd=u, env={"HOME": str(HOME), "PATH": f"{Path(WRIT).parent}:/usr/bin:/bin",
                    "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": str(HOME / "empty-gitconfig")},
                    capture_output=True, text=True, stdin=subprocess.DEVNULL) if fix else None
chk("12 323: the printed fix runs with exit 0 from main and leaves .claude/settings.json in the worktree",
    bool(fix) and p_.returncode == 0 and (uw / ".claude/settings.json").is_file(),
    f"fix={fix!r} rc={p_.returncode if p_ else None} {(p_.stdout + p_.stderr)[-300:] if p_ else ''}")

# --- 8: guard -------------------------------------------------------------------------------
g = D / "plain" / "main"; g.mkdir(parents=True)
git(g, "init", "-q", "-b", "main"); git(g, "config", "user.name", "t"); git(g, "config", "user.email", "t@localhost")
(g / "a.txt").write_text(lines10()); git(g, "add", "-A"); git(g, "commit", "-qm", "base")
ok(g, "init", "-y"); git(g, "add", "-A"); git(g, "commit", "-qm", "init", "--no-verify")
rc, r = doctor(g)
chk("8 guard: no worktree, no such finding, doctor exits 0", rc == 0 and not unconverged(r), f"rc={rc} {r.get('findings')}")

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
