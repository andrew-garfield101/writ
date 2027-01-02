#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Added second entry and Fixed 299, 300, 303):
#   "A worktree that cannot be folded cleanly (the same lines changed in both,
#    unsealed changes there, a spec there still claimed by a running agent, or
#    a path that is no longer a worktree of this repository) is skipped whole
#    with one line saying why. Finish commits the rest ... and exits 1 so
#    scripts notice; `writ finish --dry-run` prints the same lines and exits 1
#    too." Plus: one "Worktrees:" block on stdout, one closing line on stderr
#   with no "error:", a note (a removed worktree) never changes the exit code.
#
# Each scenario is its own project: main with a.txt, b.txt, c.txt (ten lines),
# `writ init -y`, sibling worktrees, specs claimed, sealed and closed inside
# their worktree (`spec done --no-seal`), then `writ finish` in main.
#   conflict  wt-x and main change a.txt line 5; wt-y changes c.txt (dry run first)
#   unsealed  wt-u seals c.txt and leaves d.txt unsealed
#   live      wt-live has an open spec claimed by a running holder (300's Left out)
#   not-wt    wt-n's path is replaced by a plain directory after its seal
#   order     wt-p and wt-q change b.txt line 3 differently, each fine against
#             main (303: the dry run names the same skip as the finish)
#   retry     the commit fails with no git user, the retry names the fold (299)
#   note      only a removed worktree: its note, exit 0
#   cc-gone   Claude Code's cleanup: .claude/worktrees/cc removed and its branch
#             worktree-cc deleted before finish; control: branch kept
#   320       a worktree made before the generated files were committed (no hook
#             settings there) with 2 unsealed changes: one ✗ line, exit 1, the dry
#             run shows the same line (worktree_unsealed_320.rs)
#   305       inside one worktree, spec sb removes one of spec sa's two lines
#             (another agent, --allow-removals) and keeps the other; before
#             finding 305 finish skipped it ("would drop 1 sealed line(s)")
#
# Strings: worktree_fold_cli.rs (Bri) pins the conflict, live, Left out, block,
# dry-run and closing lines used here. The unsealed and not-a-worktree lines
# are not pinned there; they are the forms in convergence/worktree.rs
# (SkipReason) as finish prints them, reviewed with Haris.
#
# FAILS ON 0.4.7 (0/17, fixture: `spec done` inside a worktree is "not a writ
# repository" there). 17/17 on the 0.4.8 tree (main b53ef01 plus slice 2 and fold-excused-305;
# check 13 fails before 305 with the "would drop" skip).
#
# Usage: worktree_skips.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_skips worktree-skips "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import json, os, shutil, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 17

def chk(name, ok, detail=""):
    global fails, ran
    ran += 1
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:500]}]"))
    fails += 0 if ok else 1

def env(agent=None):
    # No git identity anywhere but the repo's own config (check 10 removes it):
    # no GIT_AUTHOR_*/GIT_COMMITTER_*/EMAIL in the environment, no system or
    # global config. Since finding 304 finish takes the identity from those
    # variables first, as git does.
    e = {"HOME": str(HOME), "PATH": f"{Path(WRIT).parent}:/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
         "GIT_CONFIG_GLOBAL": str(HOME / "empty-gitconfig"), "TMPDIR": os.environ.get("TMPDIR", "/tmp")}
    if agent: e["WRIT_AGENT_ID"] = agent
    return e

def run(cwd, args, agent=None):
    p = subprocess.run(args, cwd=cwd, env=env(agent), capture_output=True, text=True, stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout, p.stderr

def git(cwd, *args):
    return run(cwd, ["git", *args])[1]

def w(cwd, *args, agent=None):
    return run(cwd, [WRIT, *args], agent)

def fixture_failed(kind, value, tb):
    # A fixture step failed (on 0.4.7: `spec done` inside a worktree is "not a
    # writ repository"). Say so as a FAIL with the count, never a bare traceback.
    print(f"FAIL fixture: {str(value).strip()[:300]}")
    print(f"{ran - fails}/{DECLARED}  ({ran} ran)")
    sys.exit(1)
sys.excepthook = fixture_failed

def numbered(pre, edits=()):
    e = dict(edits)
    return "".join(f"{e.get(i, f'{pre} {i}')}\n" for i in range(1, 11))

class P:
    def __init__(self, name):
        self.base = D / name; self.main = self.base / "main"; self.main.mkdir(parents=True)
        git(self.main, "init", "-q", "-b", "main")
        git(self.main, "config", "user.name", "t"); git(self.main, "config", "user.email", "t@localhost")
        for f, pre in (("a.txt", "a"), ("b.txt", "b"), ("c.txt", "c")):
            (self.main / f).write_text(numbered(pre))
        git(self.main, "add", "-A"); git(self.main, "commit", "-qm", "base")
        rc, o, e = w(self.main, "init", "-y"); assert rc == 0, o + e
        git(self.main, "add", "-A"); git(self.main, "commit", "-qm", "init", "--no-verify")
    def sibling(self, wid):
        git(self.main, "worktree", "add", "-q", "-b", wid, f"../{wid}")
        return self.base / wid
    def seal(self, cwd, agent, spec, rel, content):
        (cwd / rel).write_text(content)
        rc, o, e = w(cwd, "seal", "-s", "work", "--agent", agent, "--spec", spec, "--paths", rel, agent=agent)
        assert rc == 0, o + e
        return next(s["id"] for s in self.seals() if s.get("spec_id") == spec)
    def open(self, cwd, agent, spec):
        rc, o, e = w(cwd, "spec", "add", "--id", spec, "--title", spec, "--claim", agent=agent); assert rc == 0, o + e
    def done(self, cwd, agent, spec):
        rc, o, e = w(cwd, "spec", "done", spec, "--agent", agent, "-s", "done", "--no-seal", agent=agent)
        assert rc == 0, f"spec done {spec} in {cwd}: " + o + e
    def sealed_and_done(self, cwd, agent, spec, rel, content):
        self.open(cwd, agent, spec); sid = self.seal(cwd, agent, spec, rel, content); self.done(cwd, agent, spec)
        return sid
    def seals(self):
        rc, o, e = w(self.main, "log", "--all", "--format", "json", "--limit", "500")
        try: v = json.loads(o)
        except ValueError: return []
        v = v if isinstance(v, list) else v.get("seals", [])
        return sorted(v, key=lambda s: s.get("timestamp", ""), reverse=True)
    def head(self): return git(self.main, "rev-parse", "HEAD").strip()
    def head_file(self, rel): return git(self.main, "show", f"HEAD:{rel}")
    def finish(self, *extra): return w(self.main, "finish", *extra)

def lines(s): return s.splitlines()

# --- conflict, dry run first ---------------------------------------------------
p = P("conflict"); x = p.sibling("wt-x"); y = p.sibling("wt-y")
p.open(x, "ax", "sx")
p.seal(x, "ax", "sx", "a.txt", numbered("a", [(5, "a 5 from wt-x")]))
x_seal = p.seal(x, "ax", "sx", "d.txt", "d from wt-x\n")
p.done(x, "ax", "sx")
p.sealed_and_done(y, "ay", "sy", "c.txt", numbered("c", [(9, "c 9 from wt-y")]))
main_seal = p.sealed_and_done(p.main, "am", "sm", "a.txt", numbered("a", [(5, "a 5 from main")]))
X_LINE = (f"  ✗ worktree wt-x (../wt-x) not converged: changed in main (seal {main_seal[:12]}) and in wt-x "
          f"(seal {x_seal[:12]}): a.txt line 5; in ../wt-x, take main's a.txt line 5 into your copy and seal it with "
          "`writ seal --spec sx --paths a.txt`, then finish again")
head0 = p.head()
rc, o, e = p.finish("--dry-run")
block, dry = o.find("Worktrees:"), o.find("DRY RUN")
chk("1 conflict, dry run: exits 1, commits nothing, and its Worktrees block (before DRY RUN) has wt-y's → line and wt-x's ✗ line",
    rc == 1 and p.head() == head0 and "Worktrees:" in lines(o) and 0 <= block < dry
    and "  → would commit c.txt from worktree wt-y (../wt-y)" in lines(o) and X_LINE in lines(o),
    f"rc={rc} stdout={o!r}")
chk("2 conflict, dry run: stderr is one plain closing line naming wt-x and its path",
    "finish would commit 2 spec(s) and skip 1 worktree(s): wt-x (a.txt); see the lines above" in lines(e)
    and "error:" not in e and "not converged" not in e, f"stderr={e!r}")
rc, o, e = p.finish("-y")
chk("3 conflict, finish: exits 1 and prints wt-x's ✗ line once in the Worktrees block",
    rc == 1 and "Worktrees:" in lines(o) and lines(o).count(X_LINE) == 1, f"rc={rc} stdout={o!r}")
chk("4 conflict, finish: stderr is exactly the closing line, no 'error:', no skip line",
    lines(e).count("finish committed 2 spec(s) and skipped 1 worktree(s): wt-x (a.txt); see the lines above") == 1
    and "error:" not in e and "not converged" not in e, f"stderr={e!r}")
body = git(p.main, "log", "-1", "--format=%B")
a, tree = p.head_file("a.txt"), git(p.main, "ls-tree", "--name-only", "HEAD")
chk("5 conflict, finish: main's line and wt-y land, wt-x is skipped whole (no a.txt line, no d.txt), receipt converges wt-y only",
    "a 5 from main" in a and "a 5 from wt-x" not in a and "d.txt" not in tree.split()
    and "c 9 from wt-y" in p.head_file("c.txt") and "Converged worktree wt-y" in body and "Converged worktree wt-x" not in body,
    f"a.txt={a!r} tree={tree.split()} body={body!r}")

# --- unsealed ------------------------------------------------------------------
p = P("unsealed"); u = p.sibling("wt-u")
p.sealed_and_done(u, "au", "su", "c.txt", numbered("c", [(4, "c 4 from wt-u")]))
(u / "d.txt").write_text("d never sealed\n")
rc, o, e = p.finish("-y")
U_LINE = "  ✗ worktree wt-u (../wt-u) has unsealed changes: d.txt; seal them, then finish again"
chk("6 unsealed: finish exits 1, prints the unsealed line, the closing line names wt-u (d.txt), wt-u's sealed c.txt does not land",
    rc == 1 and U_LINE in lines(o)
    and lines(e).count("finish committed 0 spec(s) and skipped 1 worktree(s): wt-u (d.txt); see the lines above") == 1
    and "c 4 from wt-u" not in p.head_file("c.txt"),
    f"rc={rc} stdout={o!r} stderr={e!r}")

# --- live (300's Left out) --------------------------------------------------------
p = P("live"); lv = p.sibling("wt-live"); ok = p.sibling("wt-ok")
p.sealed_and_done(lv, "ax", "sx", "a.txt", numbered("a", [(2, "a 2 from wt-live")]))
p.open(lv, "holder", "open-x")   # claimed by this script's process, which is running
p.sealed_and_done(ok, "ay", "sy", "c.txt", numbered("c", [(3, "c 3 from wt-ok")]))
rc, o, e = p.finish("-y")
want = ["  ✗ worktree wt-live (../wt-live) is live: spec 'open-x' is claimed by 'holder', which is still running; finish again after it stops",
        "Left out: in a worktree that was skipped (1):",
        "  ·  a.txt (spec sx): its worktree wt-live was skipped, live claim",
        "  ⚠ open-x (claimed by a running process)"]
chk("7 live: finish exits 1, the live line, 300's Left out lines, the closing line naming wt-live, wt-ok lands",
    rc == 1 and all(l in lines(o) for l in want)
    and lines(e).count("finish committed 1 spec(s) and skipped 1 worktree(s): wt-live; see the lines above") == 1
    and "c 3 from wt-ok" in p.head_file("c.txt") and "a 2 from wt-live" not in p.head_file("a.txt"),
    f"rc={rc} missing={[l for l in want if l not in lines(o)]} stderr={e!r}")

# --- a path that is no longer a worktree ------------------------------------------
p = P("notwt"); n = p.sibling("wt-n")
p.sealed_and_done(n, "an", "sn", "b.txt", numbered("b", [(7, "b 7 from wt-n")]))
git(p.main, "worktree", "remove", "--force", str(n)); git(p.main, "worktree", "prune")
n.mkdir(); (n / "b.txt").write_text("someone else's checkout\n")
rc, o, e = p.finish("-y")
N_LINE = (f"  ✗ worktree wt-n (../wt-n) not converged: its path {n} is no longer a git worktree of this checkout; "
          "seal its work there, then finish again")
chk("8 not a worktree: finish exits 1 and skips it with its line; its sealed line does not land",
    rc == 1 and N_LINE in lines(o) and "b 7 from wt-n" not in p.head_file("b.txt"), f"rc={rc} stdout={o!r} stderr={e!r}")

# --- 303: the dry run names the same skip as the finish -----------------------------
p = P("order"); pp = p.sibling("wt-p"); q = p.sibling("wt-q")
p.sealed_and_done(pp, "ap", "sp", "b.txt", numbered("b", [(3, "b 3 from wt-p")]))
p.sealed_and_done(q, "aq", "sq", "b.txt", numbered("b", [(3, "b 3 from wt-q")]))
rc_d, o_d, e_d = p.finish("--dry-run")
rc_f, o_f, e_f = p.finish("-y")
skip_d = [l for l in lines(o_d) if l.startswith("  ✗ worktree ")]
skip_f = [l for l in lines(o_f) if l.startswith("  ✗ worktree ")]
commit_d = [l for l in lines(o_d) if l.startswith("  → would commit b.txt from worktree ")]
chk("9 order (303): two worktrees, same lines: the dry run commits one and skips the other, and the finish skips the same one with the same line",
    rc_d == 1 and rc_f == 1 and len(commit_d) == 1 and len(skip_d) == 1 and skip_d == skip_f,
    f"dry skips={skip_d} would commit={commit_d} finish skips={skip_f}")

# --- 299: retry after a failed commit -----------------------------------------------
p = P("retry"); s = p.sibling("wt-sib")
sib_seal = p.sealed_and_done(s, "as", "ss", "a.txt", numbered("a") + "sib line 11\n")
git(p.main, "config", "--unset", "user.name"); git(p.main, "config", "--unset", "user.email")
h0 = p.head(); rc1, o1, e1 = p.finish("-y"); h1 = p.head()
git(p.main, "config", "user.name", "t"); git(p.main, "config", "user.email", "t@localhost")
rc2, o2, e2 = p.finish("-y"); body = git(p.main, "log", "-1", "--format=%B")
chk("10 retry (299): the first commit fails with no git user and commits nothing; the retry exits 0, says wt-sib committed what it sealed, and its body names the fold",
    rc1 != 0 and h1 == h0 and rc2 == 0 and p.head() != h0
    and "  ✓ worktree wt-sib (../wt-sib): committed what it sealed (a.txt)" in lines(o2)
    and "nothing new to converge" not in (o2 + e2)
    and "Converged worktree wt-sib (branch wt-sib): seal " in body and f", from {sib_seal[:12]}" in body
    and "sib line 11" in p.head_file("a.txt"),
    f"first rc={rc1} retry rc={rc2} retry stdout={o2!r} body={body!r}")

# --- a note never changes the exit code -----------------------------------------------
p = P("note"); g = p.sibling("wt-g")
p.sealed_and_done(g, "ag", "sg", "c.txt", numbered("c", [(6, "c 6 from wt-g")]))
git(p.main, "worktree", "remove", "--force", str(g))
rc, o, e = p.finish("-y")
G_LINE = ("  ✓ worktree wt-g (../wt-g): its path is gone; committed what it sealed (c.txt); "
          "anything it left unsealed is lost with it")
chk("11 note: a removed worktree folds with its note, finish exits 0, no closing skip line",
    rc == 0 and G_LINE in lines(o) and "skipped" not in e and "c 6 from wt-g" in p.head_file("c.txt"),
    f"rc={rc} stdout={o!r} stderr={e!r}")

# --- 305: an informed removal inside one worktree folds ------------------------------
p = P("f305"); r = p.sibling("wt-r")
p.open(r, "ra", "sa")
p.seal(r, "ra", "sa", "a.txt", numbered("a").replace("a 5\n", "a 5\na 5 from sa\na 5 kept from sa\n"))
p.done(r, "ra", "sa")
p.open(r, "rb", "sb")
(r / "a.txt").write_text(numbered("a").replace("a 5\n", "a 5\na 5 kept from sa\n"))
rc_s, o_s, e_s = w(r, "seal", "-s", "drop one", "--agent", "rb", "--spec", "sb", "--paths", "a.txt",
                   "--allow-removals", "a.txt", agent="rb")
assert rc_s == 0, o_s + e_s
p.done(r, "rb", "sb")
rc, o, e = p.finish("-y")
a = p.head_file("a.txt")
rs, so, se = w(p.main, "doctor", "--survival")
chk("13 305: spec sb removes one of sa's lines inside wt-r (seal --allow-removals); finish folds it, exit 0, HEAD lacks the removed line and keeps the other, survival green and names no lost line",
    rc == 0 and "  ✓ worktree wt-r (../wt-r): committed what it sealed (a.txt)" in lines(o)
    and "a 5 from sa\n" not in a and "a 5 kept from sa\n" in a and rs == 0 and "survival green" in so + se
    and "a 5 from sa" not in (so + se), f"rc={rc} stdout={o!r} a.txt={a!r} survival={(so + se)[:300]!r}")

# --- Claude Code removes its worktree AND deletes branch worktree-<name> (Bri's probe) ---
def cc_removed(tag, delete_branch):
    p = P(tag)
    git(p.main, "worktree", "add", "-q", "-b", "worktree-cc", ".claude/worktrees/cc", "HEAD")
    cc = p.main / ".claude/worktrees/cc"
    p.sealed_and_done(cc, "ac", "scc", "c.txt", numbered("c", [(6, "c 6 from cc")]))
    git(p.main, "worktree", "remove", "--force", str(cc))
    if delete_branch: git(p.main, "branch", "-D", "worktree-cc")
    rc, o, e = p.finish("-y")
    rs, so, se = w(p.main, "doctor", "--survival")
    return rc, o, e, p.head_file("c.txt"), rs, so + se
CC_GONE = ("  ✓ worktree cc (.claude/worktrees/cc): its path is gone; committed what it sealed (c.txt); "
           "anything it left unsealed is lost with it")
for n, (tag, delete) in ((14, ("cc-branch-gone", True)), (15, ("cc-branch-kept", False))):
    rc, o, e, c, rs, sv = cc_removed(tag, delete)
    what = "and branch worktree-cc deleted" if delete else "branch kept (control)"
    chk(f"{n} Claude Code layout worktree removed, {what}: finish lands its sealed line from the store with the gone note, exit 0, survival green",
        rc == 0 and CC_GONE in lines(o) and "c 6 from cc" in c and rs == 0 and "survival green" in sv,
        f"rc={rc} stdout={o!r} stderr={e!r} survival={sv[:200]!r}")

# --- 320: a worktree made before the generated files were committed -----------------------
def unsealed_project(tag):
    """main with a.txt and c.txt, `writ init -y` left uncommitted, worktree ../wt
    (branch b) with no .claude/settings.json, one tracked edit and one new file."""
    base = D / tag; m = base / "main"; m.mkdir(parents=True)
    git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
    (m / "a.txt").write_text(numbered("a")); (m / "c.txt").write_text(numbered("c"))
    git(m, "add", "-A"); git(m, "commit", "-qm", "base")
    rc, o, e = w(m, "init", "-y"); assert rc == 0, o + e
    git(m, "worktree", "add", "-q", "../wt", "-b", "b"); wt = base / "wt"
    assert not (wt / ".claude/settings.json").exists(), "fixture: generated files are not in the worktree"
    (wt / "a.txt").write_text(numbered("a", [(4, "a 4 edited in wt")])); (wt / "new.txt").write_text("new in wt\n")
    ok_ = lambda *a: w(m, *a, agent="am")
    for args in (("spec", "add", "--id", "sm", "--title", "sm", "--claim"),):
        rc, o, e = ok_(*args); assert rc == 0, o + e
    (m / "c.txt").write_text(numbered("c", [(2, "c 2 from main")]))
    for args in (("seal", "-s", "work", "--agent", "am", "--spec", "sm", "--paths", "c.txt"),
                 ("spec", "done", "sm", "--agent", "am", "-s", "done", "--no-seal")):
        rc, o, e = ok_(*args); assert rc == 0, o + e
    return m, wt

def wt_lines(out):
    blk, on = [], False
    for l in out.splitlines():
        if l.strip() == "Worktrees:": on = True; continue
        if on and l.startswith("  ") and "worktree wt (../wt)" in l: blk.append(l)
        elif on and l.strip() and not l.startswith("  "): on = False
    return blk

m, wt = unsealed_project("f320")
base_head = git(m, "rev-parse", "HEAD").strip()
rd, od, ed = w(m, "finish", "--dry-run")
rf, of, ef = w(m, "finish", "-y")
dl, fl = wt_lines(od), wt_lines(of)
files = git(m, "show", "--name-only", "--format=", "HEAD").split()
chk("16 320: finish skips a worktree with 2 unsealed changes with one ✗ line naming it, exits 1, commits main's own work and none of the worktree's",
    rf == 1 and len(fl) == 1 and fl[0].lstrip().startswith("✗") and "unsealed" in fl[0].lower() and "2 unsealed" in fl[0]
    and git(m, "rev-parse", "HEAD").strip() != base_head and "c 2 from main" in git(m, "show", "HEAD:c.txt")
    and "new.txt" not in files and "a 4 edited in wt" not in git(m, "show", "HEAD:a.txt"),
    f"rc={rf} lines={fl} files={files} {of[-300:]!r}")
chk("17 320: the dry run shows the identical line and exits 1", rd == 1 and dl == fl and len(dl) == 1,
    f"dry rc={rd} dry={dl} finish={fl}")

# --- guard -------------------------------------------------------------------------
p = P("plain")
p.sealed_and_done(p.main, "am", "sm", "a.txt", numbered("a", [(1, "a 1 from main")]))
rc, o, e = p.finish("-y")
chk("12 guard: with no worktrees, finish exits 0 and prints no Worktrees block",
    rc == 0 and "Worktrees:" not in lines(o) and "a 1 from main" in p.head_file("a.txt"), f"rc={rc} {o!r} {e!r}")

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
