#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Added second entry, last sentence; Fixed 298):
#   "Survival ... judges committed work against main's HEAD from any checkout,
#    and never counts a converge seal as evidence that a line was meant to go."
#   and 298: "A seal is now held only to the sealed lines of specs whose work
#    is in the same checkout."
#
# CC's ruling (after finding 305): no CLI recipe makes the fold itself drop a
# sealed line (diff3 keeps both sides' additions; the WouldLoseLines skip is in
# Haris's core tests), so the CLI half is: fold a worktree into main, then lose
# the folded line on main.
#   1 a hand removal of the folded line, committed with git: doctor --survival
#     reads red, naming the line ("added by wt-x") and wt-x's seal as where it
#     came from
#   2 the red names no remover: "no seal removed them" (the converge seal that
#     carried the line onto main excuses nothing)
#   3 control: the line stays, survival reads green
#   4 298: a worktree spec seals its line in f.txt, main's spec then seals its
#     own edit of other lines of f.txt; main's seal is not refused
#   5 298: finish folds the worktree and commits both lines; survival green
#
#   6 (CC's ruling, variant 2) the same line removed by main's spec with
#     `seal --allow-removals` reads green: that seal is the removing spec's own
#     evidence, and `writ why a.txt` shows the removal on it, not on the
#     converge seal
#
#   7 325: a worktree region holding main's lines in order folds with the
#     resolution line "a.txt line 5: <wt>'s lines kept, they hold main's (main
#     seal ..., <wt> seal ...)" after the named `writ seal --spec ... --paths ...`
#   8, 9 325: a region missing one of main's lines, or holding them out of order,
#     still skips with the conflict line (Haris's f325 cases)
#
# FAILS ON 0.4.7 (0/9, fixture: no seal inside a worktree there). 9/9 on the
# 0.4.8 tree (main b53ef01 plus slice 2). Checks 4 and 5 were not run against
# a build from before the 298 fix; Haris's f298 core test is that control.
#
# Usage: worktree_fold_red.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_fold_red worktree-fold-red "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import json, os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 9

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
def ok(cwd, *a, agent=None):
    rc, o, e = run(cwd, [WRIT, *a], agent); assert rc == 0, f"writ {' '.join(a)} in {cwd.name}: {o}{e}"
    return o

def lines10(edits=(), extra_after=None):
    d = dict(edits); out = ""
    for i in range(1, 11):
        out += f"{d.get(i, f'a {i}')}\n"
        if extra_after and i == extra_after[0]: out += extra_after[1] + "\n"
    return out

def project(tag):
    m = D / tag / "main"; m.mkdir(parents=True)
    git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
    (m / "a.txt").write_text(lines10()); (m / "f.txt").write_text(lines10())
    git(m, "add", "-A"); git(m, "commit", "-qm", "base")
    ok(m, "init", "-y"); git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
    git(m, "worktree", "add", "-q", "-b", "wt-x", "../wt-x")
    return m, m.parent / "wt-x"

def folded(tag):
    m, x = project(tag)
    ok(x, "spec", "add", "--id", "sx", "--title", "sx", "--claim", agent="ax")
    (x / "a.txt").write_text(lines10(extra_after=(5, "added by wt-x")))
    ok(x, "seal", "-s", "wt-x adds a line", "--agent", "ax", "--spec", "sx", "--paths", "a.txt", agent="ax")
    ok(x, "spec", "done", "sx", "--agent", "ax", "-s", "done", "--no-seal", agent="ax")
    rc, o, e = run(m, [WRIT, "finish", "-y"]); assert rc == 0 and "added by wt-x" in git(m, "show", "HEAD:a.txt"), o + e
    seals = json.loads(ok(m, "log", "--all", "--format", "json", "--limit", "500"))
    sx = next(s["id"] for s in seals if s.get("spec_id") == "sx")
    conv = next(s["id"] for s in seals if s.get("converged_from"))
    return m, sx, conv

m, sx, conv = folded("hand")
(m / "a.txt").write_text(lines10()); git(m, "commit", "-qam", "hand removal of the folded line")
rc, o, e = run(m, [WRIT, "doctor", "--survival"]); out = o + e
red = [l for l in out.splitlines() if "[red] survival:" in l]
chk("1 hand removal committed: survival reads red, naming the line and wt-x's seal (not the converge seal)",
    "survival red" in out and red and '"added by wt-x"' in red[0] and f"added by seal {sx[:12]}" in red[0]
    and conv[:12] not in red[0], out[:800])
chk("2 the red names no remover: 'no seal removed them'", red and "no seal removed them" in red[0], red)

m, sx, conv = folded("control")
rc, o, e = run(m, [WRIT, "doctor", "--survival"]); out = o + e
chk("3 control: the folded line stays, survival reads green", rc == 0 and "survival green" in out, out[:300])

m, sx, conv = folded("allow")
ok(m, "spec", "add", "--id", "sm", "--title", "sm", "--claim", agent="am")
(m / "a.txt").write_text(lines10())
ok(m, "seal", "-s", "main removes the folded line", "--agent", "am", "--spec", "sm", "--paths", "a.txt",
   "--allow-removals", "a.txt", agent="am")
ok(m, "spec", "done", "sm", "--agent", "am", "-s", "done", "--no-seal", agent="am")
rc, o, e = run(m, [WRIT, "finish", "-y"])
rs, so, se = run(m, [WRIT, "doctor", "--survival"])
seals = json.loads(ok(m, "log", "--all", "--format", "json", "--limit", "500"))
sm_id = next(s["id"] for s in seals if s.get("spec_id") == "sm")
why = ok(m, "why", "a.txt")
blocks = {b.split(" ")[3][:12] if len(b.split(" ")) > 3 else "": b for b in why.split("\n- ")[1:]}
sm_block, conv_block = blocks.get(sm_id[:12], ""), blocks.get(conv[:12], "")
chk("6 a removal sealed by main's spec with --allow-removals reads green, and `writ why` shows the removal on that seal, not on the converge seal (CC's ruling: the removing spec's own evidence)",
    rc == 0 and rs == 0 and "survival green" in so + se and "removed `added by wt-x`" in sm_block
    and "removed" not in conv_block and "by am on `sm`" in sm_block,
    f"finish rc={rc} survival={(so + se)[:200]!r} sm={sm_block!r} conv={conv_block!r}")

m, x = project("f298")
ok(x, "spec", "add", "--id", "sw", "--title", "sw", "--claim", agent="aw")
(x / "f.txt").write_text(lines10([(8, "f 8 from wt-x")]))
ok(x, "seal", "-s", "worktree line", "--agent", "aw", "--spec", "sw", "--paths", "f.txt", agent="aw")
ok(x, "spec", "done", "sw", "--agent", "aw", "-s", "done", "--no-seal", agent="aw")
ok(m, "spec", "add", "--id", "sm", "--title", "sm", "--claim", agent="am")
(m / "f.txt").write_text(lines10([(2, "f 2 from main")]))
rc, o, e = run(m, [WRIT, "seal", "-s", "main line", "--agent", "am", "--spec", "sm", "--paths", "f.txt"], "am")
chk("4 298: main's seal of its own edit to f.txt is not refused for the worktree's sealed line", rc == 0, o + e)
ok(m, "spec", "done", "sm", "--agent", "am", "-s", "done", "--no-seal", agent="am")
rc, o, e = run(m, [WRIT, "finish", "-y"])
f = git(m, "show", "HEAD:f.txt")
rs, os_, es = run(m, [WRIT, "doctor", "--survival"])
chk("5 298: finish folds the worktree and commits both lines; survival green",
    rc == 0 and "f 2 from main" in f and "f 8 from wt-x" in f and rs == 0 and "survival green" in os_ + es,
    f"finish rc={rc} f.txt={f!r} survival={(os_ + es)[:300]!r}")

# --- 325 (CC's ruling): a worktree region that holds main's lines in order folds ------
def f325(tag, main_text):
    m, x = project(tag)
    ok(x, "spec", "add", "--id", "s-wt-a", "--title", "s-wt-a", "--claim", agent="wa")
    (x / "a.txt").write_text(lines10([(5, "a 5 from wt-a")]))
    ok(x, "seal", "-s", "wt", "--agent", "wa", "--spec", "s-wt-a", "--paths", "a.txt", agent="wa")
    ok(x, "spec", "done", "s-wt-a", "--agent", "wa", "-s", "done", "--no-seal", agent="wa")
    ok(m, "spec", "add", "--id", "s-main", "--title", "s-main", "--claim", agent="mainer")
    (m / "a.txt").write_text(main_text)
    ok(m, "seal", "-s", "main", "--agent", "mainer", "--spec", "s-main", "--paths", "a.txt", agent="mainer")
    ok(m, "spec", "done", "s-main", "--agent", "mainer", "-s", "done", "--no-seal", agent="mainer")
    rc, o, e = run(m, [WRIT, "finish", "-y"])
    return m, x, rc, o + e

m, x, rc1, out1 = f325("f325", lines10([(5, "a 5 from main")]))
cmd = "`writ seal --spec s-wt-a --paths a.txt`"
(x / "a.txt").write_text(lines10([(5, "a 5 from main\na 5 from wt-a")]))
rc_s, o_s, e_s = run(x, [WRIT, "seal", "-s", "take main's line", "--spec", "s-wt-a", "--paths", "a.txt"], "wa")
note = "a.txt line 5: wt-x's lines kept, they hold main's (main seal "
rd, od, ed = run(m, [WRIT, "finish", "--dry-run"])
rc2, o2, e2 = run(m, [WRIT, "finish", "-y"])
rs, so, se = run(m, [WRIT, "doctor", "--survival"])
chk("7 325: the conflict line names the seal command; once the worktree holds main's line in order and runs it, the dry run and finish keep the worktree's lines with the resolution line, exit 0, HEAD has both lines, survival green",
    rc1 == 1 and f"seal it with {cmd}, then finish again" in out1 and rc_s == 0
    and note in od + ed and rc2 == 0 and note in o2 + e2 and ", wt-x seal " in o2 + e2
    and "a 5 from main\na 5 from wt-a\n" in git(m, "show", "HEAD:a.txt") and rs == 0 and "survival green" in so + se,
    f"first rc={rc1} seal rc={rc_s} dry={(od + ed)[-250:]!r} finish rc={rc2} {(o2 + e2)[-250:]!r}")
for n, (tag, region, what) in ((8, ("f325missing", "m1\nw", "lacks one of main's lines")),
                               (9, ("f325order", "m2\nm1\nw", "holds main's lines out of order"))):
    m, x, rc1, _ = f325(tag, lines10([(5, "m1\nm2")]))
    (x / "a.txt").write_text(lines10([(5, region)]))
    run(x, [WRIT, "seal", "-s", "try", "--spec", "s-wt-a", "--paths", "a.txt"], "wa")
    rc2, o2, e2 = run(m, [WRIT, "finish", "-y"])
    chk(f"{n} 325: a worktree region that {what} still skips with the conflict line, exit 1, none of it committed",
        rc1 == 1 and rc2 == 1 and "not converged: changed in main" in o2 and "lines kept" not in o2 + e2
        and "\nw\n" not in git(m, "show", "HEAD:a.txt"), f"rc={rc2} {(o2 + e2)[-250:]!r}")

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
