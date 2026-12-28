#!/usr/bin/env bash
# Claim (0.4.8 CHANGELOG, Added first entry; finding 267):
#   "A seal made in a worktree records the worktree, its branch and its git
#    HEAD commit in a new signed `origin` field; seals without it hash and
#    verify exactly as before."
#
# Store A is made by the new writ: main, a sibling worktree wt-x. One seal in
# the worktree and one in main.
#   1 the worktree seal's `origin` (show --format json) is {worktree: wt-x,
#     branch: wt-x, head_commit: the worktree's HEAD when it sealed}
#   2 `verify --seal` on it: valid, content and chain hash valid, signature
#     present and valid
#   3 `verify --chain` and `verify --all-chains` on store A: valid, no failures
#   4 the main seal has no `origin` field
#   5 the OLD writ (default brew 0.4.7) verifies that plain seal: it hashes as before
# Store B is made by the OLD writ (init, two seals), then read by the new one:
#   6 the new writ lists the same seal ids as the old one
#   7 `verify --all-chains` and `verify --seal` with the new writ are valid on
#     every old seal
# A NOTE (not a check) prints what the old writ says when asked to verify the
# new origin seal. On 2026-12-28 brew 0.4.7 reports it invalid ("content_hash
# mismatch", signature valid): 0.4.7 does not know the field, so a 0.4.7 writ
# reading a 0.4.8 store calls worktree seals tampered. That goes in the note.
#
# FAILS ON 0.4.7 as WRIT_BIN (0/7, fixture: a seal inside a worktree is "not a
# writ repository" there). 7/7 on the 0.4.8 tree with brew 0.4.7 as OLD.
#
# Usage: worktree_origin_verify.sh [WRIT_BIN] [OLD_WRIT] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
OLD="$(rc_bin "${2:-/opt/homebrew/bin/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_origin_verify worktree-origin-verify "${3:-}"
echo "new: $WRIT ($("$WRIT" --version)); old: $OLD ($("$OLD" --version))"

WRIT="$WRIT" OLD="$OLD" D="$D" python3 -I - <<'PY'
import json, os, subprocess, sys
from pathlib import Path

WRIT, OLD, D = os.environ["WRIT"], os.environ["OLD"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir(); (HOME / "empty-gitconfig").write_text("")
fails = ran = 0
DECLARED = 7

def chk(name, ok, detail=""):
    global fails, ran
    ran += 1
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:400]}]"))
    fails += 0 if ok else 1

def fixture_failed(kind, value, tb):
    # A fixture step failed (on 0.4.7: a seal inside a worktree is "not a writ
    # repository"). Say so as a FAIL with the count, never a bare traceback.
    print(f"FAIL fixture: {str(value).strip()[:300]}")
    print(f"{ran - fails}/{DECLARED}  ({ran} ran)")
    sys.exit(1)
sys.excepthook = fixture_failed

def run(cwd, args):
    e = {"HOME": str(HOME), "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
         "GIT_CONFIG_GLOBAL": str(HOME / "empty-gitconfig"), "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
         "WRIT_AGENT_ID": "a1"}
    p = subprocess.run(args, cwd=cwd, env=e, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout, p.stderr

def git(cwd, *a): return run(cwd, ["git", *a])[1]

def js(binary, cwd, *a):
    rc, o, e = run(cwd, [binary, *a, "--format", "json"])
    try: return rc, json.loads(o), o + e
    except ValueError: return rc, None, o + e

def project(name, binary):
    m = D / name / "main"; m.mkdir(parents=True)
    git(m, "init", "-q", "-b", "main"); git(m, "config", "user.name", "t"); git(m, "config", "user.email", "t@localhost")
    (m / "a.txt").write_text("one\n"); (m / "b.txt").write_text("bee\n")
    git(m, "add", "-A"); git(m, "commit", "-qm", "base")
    rc, o, e = run(m, [binary, "init", "-y"]); assert rc == 0, o + e
    git(m, "add", "-A"); git(m, "commit", "-qm", "init", "--no-verify")
    rc, o, e = run(m, [binary, "spec", "add", "--id", "s1", "--title", "s1", "--claim"]); assert rc == 0, o + e
    return m

def seal(binary, cwd, rel, text):
    (cwd / rel).write_text(text)
    rc, o, e = run(cwd, [binary, "seal", "-s", "work", "--agent", "a1", "--spec", "s1", "--paths", rel])
    assert rc == 0, o + e

def seals(binary, m):
    rc, v, out = js(binary, m, "log", "--all", "--limit", "500")
    return sorted(v, key=lambda s: s.get("timestamp", ""), reverse=True) if isinstance(v, list) else []

# --- store A, made by the new writ ------------------------------------------------------
A = project("a", WRIT)
git(A, "worktree", "add", "-q", "-b", "wt-x", "../wt-x"); X = A.parent / "wt-x"
x_head = git(X, "rev-parse", "HEAD").strip()
seal(WRIT, X, "a.txt", "one\ntwo from wt-x\n")
wt_id = seals(WRIT, A)[0]["id"]
seal(WRIT, A, "b.txt", "bee\nsea from main\n")
main_id = seals(WRIT, A)[0]["id"]

rc, v, out = js(WRIT, A, "show", wt_id[:12])
origin = (v or {}).get("origin")
chk("1 the worktree seal records origin {worktree: wt-x, branch: wt-x, head_commit: the worktree's HEAD}",
    origin == {"worktree": "wt-x", "branch": "wt-x", "head_commit": x_head}, f"origin={origin} head={x_head}")

rc, v, out = js(WRIT, A, "verify", "--seal", wt_id[:12])
ok = isinstance(v, dict) and all(v.get(k) is True for k in
     ("valid", "content_hash_valid", "chain_hash_valid", "signature_present", "signature_valid"))
chk("2 verify --seal on the worktree seal: valid, hashes valid, signature present and valid", rc == 0 and ok, out)

r1, v1, o1 = js(WRIT, A, "verify", "--chain"); r2, v2, o2 = js(WRIT, A, "verify", "--all-chains")
chk("3 verify --chain and --all-chains on the new store: valid, no failures",
    r1 == 0 and r2 == 0 and isinstance(v1, dict) and v1.get("valid") is True and not v1.get("failures")
    and isinstance(v2, dict) and v2.get("all_valid") is True,
    o1 + o2)

rc, v, out = js(WRIT, A, "show", main_id[:12])
chk("4 the plain seal made in main has no origin field", isinstance(v, dict) and "origin" not in v, out[:300])

rc, v, out = js(OLD, A, "verify", "--seal", main_id[:12])
chk("5 the old writ verifies the new writ's plain seal: it hashes as before",
    rc == 0 and isinstance(v, dict) and v.get("valid") is True and v.get("content_hash_valid") is True, out[:400])

rc, v, out = js(OLD, A, "verify", "--seal", wt_id[:12])
print(f"NOTE the old writ asked to verify the origin seal: rc={rc} "
      f"{ {k: v.get(k) for k in ('valid', 'content_hash_valid', 'signature_valid', 'error')} if isinstance(v, dict) else out[:200]}")

# --- store B, made by the old writ, read by the new one --------------------------------------
B = project("b", OLD)
seal(OLD, B, "a.txt", "one\ntwo by old\n"); seal(OLD, B, "b.txt", "bee\nthree by old\n")
old_ids = [s["id"] for s in seals(OLD, B)]
new_ids = [s["id"] for s in seals(WRIT, B)]
chk("6 the new writ lists exactly the seal ids the old writ made", old_ids and old_ids == new_ids, f"old={old_ids} new={new_ids}")
bad = []
r, v, o = js(WRIT, B, "verify", "--all-chains")
if r != 0 or not isinstance(v, dict) or v.get("all_valid") is not True: bad.append(("all-chains", o[:200]))
for i in old_ids:
    r, v, o = js(WRIT, B, "verify", "--seal", i[:12])
    if r != 0 or not isinstance(v, dict) or v.get("valid") is not True: bad.append((i[:12], o[:200]))
chk("7 the new writ verifies every old seal and every chain of the old store", not bad, bad)

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
