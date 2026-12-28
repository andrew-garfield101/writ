#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Added fifth entry; Haris's slice 2):
#   "`writ finish` folds worktrees in a fixed order: the one whose sealed
#    paths overlap least with what is already folded first, then the one with
#    more seals, then by name. Worktrees that changed different lines of the
#    same file fold to the same result in any order; when two changed the
#    same lines, this order decides which one is skipped, the same way
#    whatever the worktrees are called."
#
# Each case is a fresh project: main with a.txt (ten lines), `writ init -y`,
# sibling worktrees whose spec changes a.txt and closes there; then the dry
# run and the finish.
#   1 aa has 2 seals, zz 1, both change line 5: aa folds, zz is skipped (O2)
#   2 the same with the names swapped (zz 2 seals, aa 1): zz folds, aa skipped
#   3 in both, the dry run names the same folded and skipped worktrees (O3)
#   4 the winner's line is in HEAD in both
#   5 different lines of one file (line 2 and line 8): both fold, and HEAD's
#     a.txt is the same with the names swapped
#   6 a tie (one seal each, same line): the name decides, bb before cc
#   7 least overlap (Haris's recipe): mm (3 seals, a.txt) folds first; then zz
#     (c.txt, 1 seal) before aa (a.txt, 2 seals, earlier name), since zz
#     overlaps nothing already folded; the dry run lists the same order
#   8 the same with the names swapped: mm, then the c.txt worktree, then a.txt
#
# Strings: the "✓ worktree <id>", "✗ worktree <id>" and "→ would commit ...
# from worktree <id>" line starts that worktree_fold_order.rs reads (O2, O3).
#
# The first pick cannot be decided by overlap (nothing is folded yet); the
# second pick is where it leads (Haris).
#
# FAILS ON 0.4.7 (0/8, fixture: `spec done` inside a worktree is "not a writ
# repository" there). 8/8 on the 0.4.8 tree (main b53ef01 plus slice 2).
#
# Usage: worktree_fold_order.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_fold_order worktree-fold-order "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 8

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

def lines10(edits=()):
    d = dict(edits); return "".join(f"{d.get(i, f'a {i}')}\n" for i in range(1, 11))

def project(tag):
    m = D / tag / "main"; m.mkdir(parents=True)
    git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
    (m / "a.txt").write_text(lines10()); (m / "c.txt").write_text(lines10())
    git(m, "add", "-A"); git(m, "commit", "-qm", "base")
    ok(m, "init", "-y"); git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
    return m

def worktree(m, name, line, text, seals=1, path="a.txt"):
    git(m, "worktree", "add", "-q", "-b", name, f"../{name}"); wt = m.parent / name
    spec = f"s-{name}"
    ok(wt, "spec", "add", "--id", spec, "--title", spec, "--claim", agent=name)
    for i in range(seals):   # earlier seals carry a draft line 9 that the last one drops (as O2's fixture)
        edits = [(line, text)] + ([(9, f"a 9 draft {i}")] if i + 1 < seals else [])
        (wt / path).write_text(lines10(edits))
        ok(wt, "seal", "-s", "work", "--agent", name, "--spec", spec, "--paths", path, agent=name)
    ok(wt, "spec", "done", spec, "--agent", name, "-s", "done", "--no-seal", agent=name)

def folded(out):
    r = []
    for l in out.splitlines():
        l = l.strip()
        if l.startswith("✓ worktree "): r.append(l.split()[2])
        elif l.startswith("→ would commit") and " from worktree " in l: r.append(l.split(" from worktree ")[1].split()[0])
    return r

def skipped(out): return [l.strip().split()[2] for l in out.splitlines() if l.strip().startswith("✗ worktree ")]

results = {}
for first, second in (("aa", "zz"), ("zz", "aa")):
    m = project(f"o2-{first}")
    worktree(m, first, 5, f"a 5 from {first}", seals=2)
    worktree(m, second, 5, f"a 5 from {second}", seals=1)
    rd, od, ed = run(m, [WRIT, "finish", "--dry-run"])
    rf, of, ef = run(m, [WRIT, "finish", "-y"])
    results[first] = (rd, folded(od), skipped(od), rf, folded(of), skipped(of), git(m, "show", "HEAD:a.txt"))
r = results["aa"]
chk("1 aa with 2 seals and zz with 1 change line 5: finish folds aa and skips zz, exit 1",
    r[3] == 1 and r[4] == ["aa"] and r[5] == ["zz"], r[:6])
r = results["zz"]
chk("2 names swapped (zz 2 seals, aa 1): finish folds zz and skips aa", r[3] == 1 and r[4] == ["zz"] and r[5] == ["aa"], r[:6])
chk("3 in both orders the dry run names the same folded and skipped worktrees as the finish",
    all(v[0] == 1 and (v[1], v[2]) == (v[4], v[5]) for v in results.values()), {k: v[:6] for k, v in results.items()})
chk("4 the winner's line is in HEAD in both orders",
    "a 5 from aa\n" in results["aa"][6] and "a 5 from zz\n" in results["zz"][6], {k: v[6] for k, v in results.items()})

heads = []
for x, y in (("wx", "wy"), ("wy", "wx")):
    m = project(f"diff-{x}")
    worktree(m, x, 2, "a 2 changed"); worktree(m, y, 8, "a 8 changed")
    rf, of, ef = run(m, [WRIT, "finish", "-y"])
    heads.append((rf, sorted(folded(of)), git(m, "show", "HEAD:a.txt")))
chk("5 different lines of one file: both fold, and HEAD's a.txt is the same with the names swapped",
    all(h[0] == 0 and h[1] == ["wx", "wy"] for h in heads) and heads[0][2] == heads[1][2]
    and "a 2 changed" in heads[0][2] and "a 8 changed" in heads[0][2], heads)

m = project("tie")
worktree(m, "cc", 5, "a 5 from cc"); worktree(m, "bb", 5, "a 5 from bb")
rf, of, ef = run(m, [WRIT, "finish", "-y"])
chk("6 a tie (one seal each, same line): the name decides, bb folds and cc is skipped",
    rf == 1 and folded(of) == ["bb"] and skipped(of) == ["cc"], f"rc={rf} folded={folded(of)} skipped={skipped(of)}")

# --- least overlap (Haris's recipe): the second pick goes to the worktree whose
# sealed paths overlap least with what is already folded --------------------------------
orders = {}
for tag, a_side, c_side, a_seals, c_seals in (("lo1", "aa", "zz", 2, 1), ("lo2", "zz", "aa", 2, 1)):
    m = project(tag)
    worktree(m, "mm", 2, "a 2 from mm", seals=3)                      # most seals: first
    worktree(m, a_side, 8, f"a 8 from {a_side}", seals=a_seals)       # a.txt: overlaps mm
    worktree(m, c_side, 4, f"c 4 from {c_side}", seals=c_seals, path="c.txt")   # no overlap
    rd, od, ed = run(m, [WRIT, "finish", "--dry-run"])
    rf, of, ef = run(m, [WRIT, "finish", "-y"])
    orders[tag] = (rf, folded(of), folded(od), a_side, c_side)
r = orders["lo1"]
chk("7 least overlap: mm (3 seals) first, then zz (c.txt, overlaps nothing folded) before aa (a.txt, 2 seals, earlier name); the dry run lists the same order",
    r[0] == 0 and r[1] == ["mm", "zz", "aa"] and r[2] == r[1], r)
r = orders["lo2"]
chk("8 names swapped (aa now on c.txt with 1 seal, zz on a.txt with 2): still mm, then the c.txt worktree, then the a.txt one",
    r[0] == 0 and r[1] == ["mm", "aa", "zz"] and r[2] == r[1], r)

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
