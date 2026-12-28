#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Added first entry; findings 267, 268):
#   "Every writ command, and the auto seal hook, finds the store the same way:
#    `WRIT_DIR` when set, otherwise the first directory up from where it runs
#    that holds `.writ/` or `.git`; when that is a linked worktree ... git's
#    common directory leads to the main checkout, whose `.writ/` is the store.
#    So `writ status`, `seal`, `doctor`, `log` and `show` work inside a worktree
#    ... and from any subdirectory, with paths relative to that checkout; a
#    path you type is taken relative to the directory you typed it in."
#
# One project (main, a sibling worktree ../wt-sib, a Claude Code layout
# worktree .claude/worktrees/cc), each with a subdirectory `sub/`. From each
# place, `status --format json`, `doctor` and `log --all` succeed with no
# "not a writ repository" (the read set of worktree_267.rs), and a seal of a
# path typed relative to that place is recorded relative to its checkout top
# (`sub/g.txt`, `a.txt` for `../a.txt`), never with the worktree's location in
# it, and no second store appears. A second project's store named by WRIT_DIR
# wins over discovery, in main and inside a worktree. Guard: outside any
# checkout, `writ status` is still "not a writ repository".
#
# From Amis's review: the PostToolUse hook fired from a subdirectory of main
# and of the sibling seals into main's store with the checkout relative path,
# and a WRIT_DIR naming a missing directory fails every command with "not a
# writ repository" and never falls back to discovery (an existing empty
# WRIT_DIR is not pinned: its error is not stable).
#
# Strings: only "not a writ repository" (worktree_267.rs read_commands_find_main).
#
# FAILS ON 0.4.7 (2/14; 11 and 12 pass): 0.4.7 has no discovery, so every
# command must run at the top of a checkout that holds .writ/. 14/14 on the
# 0.4.8 tree.
#
# Usage: worktree_discovery.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_discovery worktree-discovery "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import json, os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 14

def chk(name, ok, detail=""):
    global fails, ran
    ran += 1
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:400]}]"))
    fails += 0 if ok else 1

def run(cwd, args, extra=None):
    e = {"HOME": str(HOME), "PATH": f"{Path(WRIT).parent}:/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
         "GIT_CONFIG_GLOBAL": str(HOME / "empty-gitconfig"), "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
         "WRIT_AGENT_ID": "a1"}
    e.update(extra or {})
    p = subprocess.run(args, cwd=cwd, env=e, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout + p.stderr, p.stdout

def git(cwd, *a): return run(cwd, ["git", *a])[2]
def w(cwd, *a, extra=None): return run(cwd, [WRIT, *a], extra)

def project(name):
    m = D / name / "main"; m.mkdir(parents=True)
    git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
    (m / "a.txt").write_text("one\ntwo\n"); (m / "sub").mkdir(); (m / "sub" / "keep.txt").write_text("k\n")
    git(m, "add", "-A"); git(m, "commit", "-qm", "base")
    rc, out, _ = w(m, "init", "-y"); assert rc == 0, out
    git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
    rc, out, _ = w(m, "spec", "add", "--id", "s1", "--title", "s1", "--claim"); assert rc == 0, out
    return m

def sealed_paths(m, extra=None):
    rc, out, so = w(m, "log", "--all", "--format", "json", "--limit", "500", extra=extra)
    try: v = json.loads(so)
    except ValueError: return []
    v = v if isinstance(v, list) else v.get("seals", [])
    return [c["path"] for s in v for c in s.get("changes", [])]

def seal_ids(m, extra=None):
    rc, out, so = w(m, "log", "--all", "--format", "json", "--limit", "500", extra=extra)
    try: v = json.loads(so)
    except ValueError: return []
    v = v if isinstance(v, list) else v.get("seals", [])
    return sorted(s["id"] for s in v)

def stores():
    return sorted(str(p.relative_to(D)) for p in D.rglob(".writ") if p.is_dir() and "home" not in p.parts)

def reads(cwd):
    bad = []
    for args in (["status", "--format", "json"], ["doctor"], ["log", "--all"]):
        rc, out, _ = w(cwd, *args)
        if rc != 0 or "not a writ repository" in out: bad.append((args, rc, out[:160]))
    return bad

def seal(cwd, typed):
    rc, out, _ = w(cwd, "seal", "-s", "work", "--agent", "a1", "--spec", "s1", "--paths", typed)
    return rc, out

M = project("p")
git(M, "worktree", "add", "-q", "-b", "wt-sib", "../wt-sib")
git(M, "worktree", "add", "-q", "-b", "worktree-cc", ".claude/worktrees/cc", "HEAD")
SIB, CC = M.parent / "wt-sib", M / ".claude/worktrees/cc"
ONE = ["p/main/.writ"]

bad = reads(M / "sub")
chk("1 main/sub: status, doctor and log --all find the store", not bad, bad)
(M / "sub" / "g.txt").write_text("g from main/sub\n")
rc, out = seal(M / "sub", "g.txt")
chk("2 main/sub: `seal --paths g.txt` is recorded as sub/g.txt; one store",
    rc == 0 and "sub/g.txt" in sealed_paths(M) and stores() == ONE, f"rc={rc} {out[-200:]!r} {stores()}")

bad = reads(SIB) + reads(SIB / "sub")
chk("3 sibling worktree, top and sub/: the read commands find main's store", not bad, bad)
(SIB / "sub" / "h.txt").write_text("h from wt-sib/sub\n")
rc, out = seal(SIB / "sub", "h.txt")
paths = sealed_paths(M)
chk("4 sibling/sub: `seal --paths h.txt` is recorded as sub/h.txt, nothing carries the worktree's location; one store",
    rc == 0 and "sub/h.txt" in paths and not any("wt-sib" in p or p.startswith(".claude/worktrees") for p in paths)
    and stores() == ONE, f"rc={rc} {out[-200:]!r} paths={paths} stores={stores()}")

(SIB / "a.txt").write_text("one\ntwo\nthree in wt-sib\n")
before = sealed_paths(M).count("a.txt")
rc, out = seal(SIB / "sub", "../a.txt")
chk("5 sibling/sub: a typed `../a.txt` is taken relative to where it was typed and recorded as a.txt",
    rc == 0 and sealed_paths(M).count("a.txt") == before + 1 and not any(".." in p for p in sealed_paths(M)),
    f"rc={rc} {out[-200:]!r} paths={sealed_paths(M)}")

(CC / "sub").mkdir(exist_ok=True)
bad = reads(CC) + reads(CC / "sub")
chk("6 Claude Code layout, top and sub/: the read commands find main's store", not bad, bad)
(CC / "f.txt").write_text("f in cc\n")
rc, out = seal(CC, "f.txt")
paths = sealed_paths(M)
chk("7 Claude Code layout: `seal --paths f.txt` is recorded as f.txt, never .claude/worktrees/cc/f.txt; one store",
    rc == 0 and "f.txt" in paths and not any(p.startswith(".claude/worktrees") for p in paths) and stores() == ONE,
    f"rc={rc} {out[-200:]!r} paths={paths} stores={stores()}")

rc2, out2, _ = w(SIB / "sub", "log", "--all", "--format", "json", "--limit", "1")
sid = (json.loads(out2) or [{}])[0].get("id", "") if rc2 == 0 else ""
rc3, out3, _ = w(SIB / "sub", "show", sid[:12]) if sid else (1, "no seal id", "")
chk("8 sibling/sub: `writ show <seal>` reads main's store", rc3 == 0 and "not a writ repository" not in out3, f"rc={rc3} {out3[:200]!r}")

O = project("other")
(O / "o.txt").write_text("only in other\n"); seal(O, "o.txt")
theirs, ostore = seal_ids(O), O / ".writ"
chk("9 WRIT_DIR in main: log --all is the named store's, not main's",
    seal_ids(M, {"WRIT_DIR": str(ostore)}) == theirs and theirs != seal_ids(M), "")
chk("10 WRIT_DIR inside a worktree: the named store wins over the worktree's main",
    seal_ids(SIB / "sub", {"WRIT_DIR": str(ostore)}) == theirs, "")
chk("11 one store per project after everything: no .writ/ in a worktree or subdirectory",
    stores() == ["other/main/.writ", "p/main/.writ"], stores())

def hook(cwd, rel_from_cwd):
    """Fire the PostToolUse writ hook from main's settings, process cwd and
    payload cwd = `cwd`, as Claude Code does for a session in that directory."""
    st = json.loads((M / ".claude/settings.json").read_text())
    cmds = [h["command"] for e in st["hooks"]["PostToolUse"] for h in e["hooks"] if "writ" in h["command"]]
    f = cwd / rel_from_cwd
    payload = {"session_id": "55555555-5555-4555-8555-555555555555", "transcript_path": str(HOME / "t.jsonl"),
               "cwd": str(cwd), "hook_event_name": "PostToolUse", "permission_mode": "bypassPermissions",
               "tool_name": "Write", "tool_input": {"file_path": str(f), "content": f.read_text()},
               "tool_response": {"type": "create", "filePath": str(f)}, "tool_use_id": "toolu_disc_" + f.name}
    e = {"HOME": str(HOME), "PATH": f"{Path(WRIT).parent}:/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
         "GIT_CONFIG_GLOBAL": str(HOME / "empty-gitconfig"), "CLAUDECODE": "1",
         "CLAUDE_CODE_SESSION_ID": "55555555-5555-4555-8555-555555555555"}
    for c in cmds:
        subprocess.run(["sh", "-c", c], cwd=cwd, env=e, input=json.dumps(payload), capture_output=True, text=True)

(M / "sub" / "hm.txt").write_text("written by the hook in main/sub\n")
(SIB / "sub" / "hs.txt").write_text("written by the hook in wt-sib/sub\n")
hook(M / "sub", "hm.txt"); hook(SIB / "sub", "hs.txt")
paths = sealed_paths(M)
chk("13 the hook fired from main/sub and from the sibling's sub/ seals into main's store as sub/hm.txt and sub/hs.txt (Amis's review)",
    "sub/hm.txt" in paths and "sub/hs.txt" in paths and stores() == ["other/main/.writ", "p/main/.writ"],
    f"paths={paths} stores={stores()}")

missing = D / "no-such-store"
bad = []
for cwd in (M, SIB / "sub"):
    for args in (["status"], ["log", "--all"], ["doctor"]):
        rc, out, _ = w(cwd, *args, extra={"WRIT_DIR": str(missing)})
        if rc == 0 or "not a writ repository" not in out: bad.append((str(cwd.relative_to(D)), args, rc, out[:120]))
chk("14 WRIT_DIR naming a directory that does not exist: every command fails 'not a writ repository', never falls back, creates nothing",
    not bad and not missing.exists() and stores() == ["other/main/.writ", "p/main/.writ"], bad)

lone = D / "lone"; lone.mkdir()
rc, out, _ = w(lone, "status")
chk("12 guard: outside any checkout, status is still 'not a writ repository'", rc != 0 and "not a writ repository" in out, f"rc={rc} {out!r}")

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
