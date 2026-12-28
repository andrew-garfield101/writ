#!/usr/bin/env bash
# Format: section 0 of djo-notes-interop.md (survival.tier is "finish").
# Claim (0.4.8, sprint 12 item 5; format agreed by Djo and Haris in
# TEAM_WRIT_DOCS docs/sprints/sprint-12-inputs/djo-notes-interop.md, CC's rulings
# 2026-12-28). The release note may claim only this much:
#   "writ writes a per-commit record under refs/notes/writ that any git can read
#    with `git log --notes=writ`; push it with `git push origin refs/notes/writ`."
#
# A scratch repo with a bare remote, the git identity in its own config set to
# known strings, `writ init -y`, two specs by two agent ids (a1 seals x.txt, a2
# seals y.txt), then one `writ finish -y`.
#   1 `git notes --ref=writ show HEAD` exits 0; the note is one JSON object with
#     format 1, writ, and finish_commit equal to HEAD
#   2 specs names s1 and s2; seals maps every seal to its spec and agent; paths
#     lists each path's seals, oldest first; exit 0; truncated []
#   3 survival: verdict green, tier "finish" (finish's own gate, Haris), checked > 0,
#     lost 0; seals keys are 64 hex
#   4 the note holds no git identity: neither the repo's user.name/user.email
#     nor the GIT_AUTHOR_*/GIT_COMMITTER_* values set for the finish
#   5 with a remote, finish prints "notes: refs/notes/writ written; push them
#     with `git push origin refs/notes/writ`"; a project with no remote prints
#     no notes line (and still has its note)
#   6 `writ finish -y --no-notes` writes no note and prints no notes line
#   7 a plain `git push origin main` leaves the remote without refs/notes/writ;
#     `git push origin refs/notes/writ` puts it there; a fresh clone that runs
#     `git fetch origin refs/notes/writ:refs/notes/writ` shows the same note
#   8 amend after finish, both shapes: with no rewrite config the old commit
#     keeps its note and the amended HEAD has none; with
#     GIT_NOTES_REWRITE_REF=refs/notes/writ the note is copied and its
#     finish_commit still names the old commit (CC ruling (ii): writ never sets
#     notes.rewriteRef; our landing sets the env var on amend)
#   9 guard: a fold commit's note has converged naming the worktree, its branch
#     and the converge seal, skipped []; a finish that skipped a worktree
#     writes a note with exit 1 and skipped naming it
#
# FAILS on any writ before the writer lands (Haris, item 5): there is no note,
# and checks 1 to 9 say so. Not in CI.
#
# Usage: finish_notes.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR GIT_NOTES_REWRITE_REF
rc_setup .finish_notes finish-notes "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import json, os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 9
NAME, EMAIL = "Fixture Person", "fixture.person@example.invalid"
ENV_ID = {"GIT_AUTHOR_NAME": "Env Author", "GIT_AUTHOR_EMAIL": "env.author@example.invalid",
          "GIT_COMMITTER_NAME": "Env Committer", "GIT_COMMITTER_EMAIL": "env.committer@example.invalid"}
LINE = "notes: refs/notes/writ written; push them with `git push origin refs/notes/writ`"

def chk(name, ok, detail=""):
    global fails, ran
    ran += 1
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:400]}]"))
    fails += 0 if ok else 1

def fixture_failed(kind, value, tb):
    print(f"FAIL fixture: {str(value).strip()[:300]}")
    print(f"{ran - fails}/{DECLARED}  ({ran} ran)")
    sys.exit(1)
sys.excepthook = fixture_failed

def run(cwd, args, agent=None, extra=None):
    e = {"HOME": str(HOME), "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
         "GIT_CONFIG_GLOBAL": str(HOME / "empty-gitconfig"), "TMPDIR": os.environ.get("TMPDIR", "/tmp")}
    if agent: e["WRIT_AGENT_ID"] = agent
    e.update(extra or {})
    p = subprocess.run(args, cwd=cwd, env=e, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout, p.stderr

def git(cwd, *a, extra=None): return run(cwd, ["git", *a], extra=extra)
def ok(cwd, *a, agent=None):
    rc, o, e = run(cwd, [WRIT, *a], agent); assert rc == 0, f"writ {' '.join(a)} in {cwd.name}: {o}{e}"
    return o

def note(cwd, rev="HEAD"):
    rc, o, e = git(cwd, "notes", "--ref=writ", "show", rev)
    if rc != 0: return None, o + e
    try: return json.loads(o), o
    except ValueError as x: return None, f"not JSON ({x}): {o[:200]!r}"

def head(cwd): return git(cwd, "rev-parse", "HEAD")[1].strip()

def project(name, remote=True):
    m = D / name / "main"; m.mkdir(parents=True)
    git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", NAME); git(m, "config", "user.email", EMAIL)
    for f in ("x.txt", "y.txt"): (m / f).write_text("one\ntwo\n")
    git(m, "add", "-A"); git(m, "commit", "-qm", "base")
    ok(m, "init", "-y"); git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
    if remote:
        r = D / name / "remote.git"; git(D / name, "init", "-q", "--bare", "--initial-branch=main", str(r))
        git(m, "remote", "add", "origin", str(r)); git(m, "push", "-q", "origin", "main")
    return m

def two_specs(m):
    for agent, spec, f in (("a1", "s1", "x.txt"), ("a2", "s2", "y.txt")):
        ok(m, "spec", "add", "--id", spec, "--title", spec, "--claim", agent=agent)
        (m / f).write_text(f"one\ntwo\nthree by {agent}\n")
        ok(m, "seal", "-s", f"{agent} work", "--agent", agent, "--spec", spec, "--paths", f, agent=agent)
        ok(m, "spec", "done", spec, "--agent", agent, "-s", "done", "--no-seal", agent=agent)

# --- 1 to 5: the note on a finish with a remote ------------------------------------------
m = project("main1"); two_specs(m)
rc_f, o_f, e_f = run(m, [WRIT, "finish", "-y"], extra=ENV_ID)
n, raw = note(m)
chk("1 the finish commit carries a refs/notes/writ note: JSON, format 1, writ, finish_commit = HEAD",
    rc_f == 0 and isinstance(n, dict) and n.get("format") == 1 and str(n.get("writ", "")).startswith("0.")
    and n.get("finish_commit") == head(m), f"finish rc={rc_f} note={raw[:300]!r}")
n = n or {}
seals = n.get("seals") or {}; paths = n.get("paths") or {}
chk("2 specs names s1 and s2; seals maps each seal to its spec and agent; paths lists each path's seals; exit 0; truncated []",
    sorted(s.get("id") for s in n.get("specs", [])) == ["s1", "s2"]
    and seals and all(len(k) == 64 for k in seals) and all(v.get("spec") in ("s1", "s2") and v.get("agent") in ("a1", "a2") for v in seals.values())
    and set(paths) >= {"x.txt", "y.txt"} and all(all(sid in seals for sid in v) for v in paths.values())
    and n.get("exit") == 0 and n.get("truncated") == [], json.dumps(n)[:400])
sv = n.get("survival") or {}
chk("3 survival: verdict green, tier finish (finish's own gate), checked > 0, lost 0",
    sv.get("verdict") == "green" and sv.get("tier") == "finish"
    and (sv.get("checked") or 0) > 0 and sv.get("lost") == 0, sv)
chk("4 the note holds no git identity (repo config or GIT_AUTHOR_*/GIT_COMMITTER_*)",
    bool(raw) and n != {} and not any(x in raw for x in [NAME, EMAIL, *ENV_ID.values()]), raw[:300])
m2 = project("noremote", remote=False); two_specs(m2)
rc2, o2, e2 = run(m2, [WRIT, "finish", "-y"])
n2, _ = note(m2)
chk("5 with a remote finish prints the notes line; with no remote it prints none and still writes the note",
    LINE in o_f.splitlines() + e_f.splitlines() and isinstance(n2, dict)
    and "notes:" not in o2 + e2, f"with remote: {(o_f + e_f)[-300:]!r} no remote note={n2 is not None} {(o2 + e2)[-200:]!r}")

# --- 6: --no-notes -------------------------------------------------------------------------
m3 = project("nonotes"); two_specs(m3)
rc3, o3, e3 = run(m3, [WRIT, "finish", "-y", "--no-notes"])
listed = git(m3, "notes", "--ref=writ", "list")[1].strip()
chk("6 finish --no-notes writes no note and prints no notes line",
    rc3 == 0 and listed == "" and "notes:" not in o3 + e3, f"rc={rc3} notes={listed!r} {(o3 + e3)[-200:]!r}")

# --- 7: push and fetch round trip --------------------------------------------------------------
r = D / "main1" / "remote.git"
git(m, "push", "-q", "origin", "main")
before = git(r, "for-each-ref", "--format=%(refname)", "refs/notes")[1].strip()
git(m, "push", "-q", "origin", "refs/notes/writ")
after = git(r, "for-each-ref", "--format=%(refname)", "refs/notes")[1].strip()
c = D / "main1" / "clone"; git(D / "main1", "clone", "-q", str(r), str(c))
git(c, "fetch", "-q", "origin", "refs/notes/writ:refs/notes/writ")
fc = head(m)
nc, _ = note(c, fc)
chk("7 a plain push leaves the remote without notes; pushing refs/notes/writ puts them there; a clone fetches the same note",
    before == "" and after == "refs/notes/writ" and isinstance(nc, dict) and nc == note(m, fc)[0],
    f"before={before!r} after={after!r} clone note={nc is not None}")

# --- 8: amend after finish, both shapes ------------------------------------------------------
old = head(m)
git(m, "commit", "-q", "--amend", "-m", "amended by hand")
plain_new, _ = note(m); plain_old, _ = note(m, old)
m4 = project("rewrite"); two_specs(m4); run(m4, [WRIT, "finish", "-y"])
old4 = head(m4)
git(m4, "commit", "-q", "--amend", "-m", "amended with rewrite", extra={"GIT_NOTES_REWRITE_REF": "refs/notes/writ"})
copied, _ = note(m4)
chk("8 amend: without rewrite config the old commit keeps its note and the new HEAD has none; with GIT_NOTES_REWRITE_REF the note is copied and finish_commit names the old commit",
    plain_new is None and isinstance(plain_old, dict) and isinstance(copied, dict)
    and copied.get("finish_commit") == old4 and head(m4) != old4,
    f"plain new={plain_new is not None} plain old={plain_old is not None} copied={copied}")

# --- 9: worktrees: a fold and a skip ---------------------------------------------------------
m5 = project("fold", remote=False)
git(m5, "worktree", "add", "-q", "-b", "wt-a", "../wt-a"); a = m5.parent / "wt-a"
git(m5, "worktree", "add", "-q", "-b", "wt-b", "../wt-b"); b = m5.parent / "wt-b"
for wt, agent, spec, text in ((a, "aa", "sa", "one\ntwo from wt-a\n"), (b, "ab", "sb", "one\ntwo from wt-b\n")):
    ok(wt, "spec", "add", "--id", spec, "--title", spec, "--claim", agent=agent)
    (wt / "x.txt").write_text(text)
    ok(wt, "seal", "-s", "wt work", "--agent", agent, "--spec", spec, "--paths", "x.txt", agent=agent)
    ok(wt, "spec", "done", spec, "--agent", agent, "-s", "done", "--no-seal", agent=agent)
rc5, o5, e5 = run(m5, [WRIT, "finish", "-y"])   # wt-a and wt-b change the same line: one folds, one is skipped
n5, raw5 = note(m5); n5 = n5 or {}
conv = n5.get("converged") or []; skip = n5.get("skipped") or []
chk("9 a finish that folded one worktree and skipped the other: exit 1 in the note, converged names the folded worktree, its branch and converge seal, skipped names the other",
    rc5 == 1 and n5.get("exit") == 1 and len(conv) == 1 and conv[0].get("worktree") in ("wt-a", "wt-b")
    and conv[0].get("branch") == conv[0].get("worktree") and conv[0].get("converge_seal")
    and len(skip) == 1 and skip[0].get("worktree") in ("wt-a", "wt-b") and skip[0]["worktree"] != conv[0]["worktree"],
    f"finish rc={rc5} note={raw5[:300]!r}")

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
