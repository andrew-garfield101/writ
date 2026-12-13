#!/usr/bin/env bash
# Claim (0.4.7 plan item 8; finding 233; to become the note sentence):
#   "Hooks no longer pin the path of the writ that ran writ init. Each hook
#    command finds writ when it runs: WRIT_BIN when set, then PATH, then the
#    usual install locations (Homebrew, ~/.local/bin for pipx and uv, cargo,
#    pip --user), so a .claude/settings.json made on one machine seals on
#    another. When no writ is found the hook says so in one line and the edit
#    stays unsealed; it never fails the tool."
#
# Based on Djo's driver (scratchpad/djo233/x233.sh). Machine A runs
# `writ init -y` with writ at A on PATH; then A is removed and writ is only at
# $HOME/.local/bin (B) under a scratch HOME, with PATH=/usr/bin:/bin, and the
# PostToolUse hook from settings.json runs for the agent's first edit. B is a
# wrapper that records its run, then execs the binary under test. The three
# fixed system locations (/opt/homebrew/bin, /usr/local/bin, linuxbrew) are
# rewritten to absent paths in the command for checks 1 and 3, so a writ
# installed on this machine (brew) cannot stand in for B; check 2 asserts the
# order of all six locations as written. The seal must carry a spec id: the
# bridge import already seals a.py. Windows (Git Bash, .exe names) is not
# checked here.
#
# FAILS ON 0.4.6 AND ON da3afd7: their hooks pin `F='<path of A>'` and fall
# back to PATH only (checks 1 to 4 fail). Passes once item 8 lands.
#
# Usage: hook_resolver_233.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
FIX="$ROOT/crates/writ-cli/tests/fixtures/claude_hooks"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN
rc_setup .hook_resolver_233 hook-resolver-233 "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" FIX="$FIX" D="$D" python3 - <<'PY'
import json, os, shutil, stat, subprocess, sys
from pathlib import Path

WRIT, FIX, D = os.environ["WRIT"], Path(os.environ["FIX"]), Path(os.environ["D"])
SESSION = "00000000-0000-4000-8000-0000000002ff"
LOCATIONS = ["/opt/homebrew/bin/writ", "/usr/local/bin/writ",
             "/home/linuxbrew/.linuxbrew/bin/writ", "$HOME/.local/bin/writ",
             "${CARGO_HOME:-$HOME/.cargo}/bin/writ", "$HOME/Library/Python/3.*/bin/writ"]
SYSTEM = LOCATIONS[:3]
fails = 0

def chk(name, ok, detail=""):
    global fails
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:400]}]"))
    fails += 0 if ok else 1

def wrapper(at, tag, home, real=True):
    at.parent.mkdir(parents=True, exist_ok=True)
    tail = f"exec '{WRIT}' \"$@\"" if real else "exit 0"
    at.write_text(f"#!/bin/sh\necho {tag} >> '{home}/ran'\n{tail}\n")
    at.chmod(at.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

def machines(name):
    t = D / name
    a, home, proj = t / "a/bin", t / "home", t / "proj"
    for d in (a, home / ".local/bin", proj):
        d.mkdir(parents=True)
    shutil.copy(WRIT, a / "writ")
    def git(*args):
        subprocess.run(["git", *args], cwd=proj, check=True, capture_output=True)
    git("init", "-q", "-b", "main")
    (proj / "a.py").write_text("def a():\n    return 1\n")
    git("add", "-A")
    git("-c", "user.name=ci", "-c", "user.email=ci@localhost", "commit", "-qm", "base")
    r = subprocess.run([str(a / "writ"), "init", "-y"], cwd=proj, capture_output=True, text=True,
                       env={"HOME": str(home), "PATH": f"{a}:/usr/bin:/bin"})
    if r.returncode != 0:
        print(f"FAIL setup: init on A exited {r.returncode}: {r.stdout}{r.stderr}")
        sys.exit(1)
    return t, a, home, proj

def commands(proj):
    s = json.loads((proj / ".claude/settings.json").read_text())
    return [(ev, h["command"]) for ev, es in s["hooks"].items() for e in es
            for h in e.get("hooks", []) if "writ" in h.get("command", "")]

def post(proj):
    return next(c for ev, c in commands(proj) if ev == "PostToolUse")

def edit_json(proj):
    v = json.loads((FIX / "post_tool_use_edit_main.json").read_text())
    v.update(cwd=str(proj), session_id=SESSION)
    v["tool_input"]["file_path"] = v["tool_response"]["filePath"] = str(proj / "a.py")
    return json.dumps(v)

def run_hook(proj, home, cmd, path, extra=None):
    env = {"HOME": str(home), "PATH": path, "CLAUDECODE": "1", "CLAUDE_CODE_SESSION_ID": SESSION}
    env.update(extra or {})
    return subprocess.run(["/bin/sh", "-c", cmd], cwd=proj, input=edit_json(proj),
                          capture_output=True, text=True, env=env)

def hermetic(cmd):
    for l in SYSTEM:
        cmd = cmd.replace(l, "/nonexistent/233/writ")
    return cmd

# 1: the exit test.
t, a, home, proj = machines("exit")
shutil.rmtree(a)
wrapper(home / ".local/bin/writ", "B", home)
(proj / "a.py").write_text("def a():\n    return 2\n")
cmd = hermetic(post(proj))
r = run_hook(proj, home, cmd, "/usr/bin:/bin")
log = subprocess.run([WRIT, "log", "--all", "--format", "json"], cwd=proj, capture_output=True,
                     text=True, env={"HOME": str(home), "PATH": "/usr/bin:/bin"})
seals = json.loads(log.stdout or "[]")
n = sum(1 for s in seals if s.get("spec_id")
        and any(c.get("path") == "a.py" for c in s.get("changes", [])))
ran = (home / "ran").read_text() if (home / "ran").exists() else ""
chk("1 settings.json from A, writ only at B ($HOME/.local/bin): the first edit is sealed by B",
    n >= 1 and "B" in ran, f"spec seals of a.py {n}; ran {ran!r}; hook {r.stdout}{r.stderr}; command {cmd[:140]}")

# 2: every command is one resolver line in the ruled order.
t, a, home, proj = machines("shape")
bad = []
for ev, c in commands(proj):
    idx = [c.find(x) for x in ["WRIT_BIN", "command -v writ", *LOCATIONS]]
    if "\n" in c or "F='" in c or str(a) in c or -1 in idx or idx != sorted(idx):
        bad.append(f"{ev}: {c[:120]}")
chk("2 every hook command is one line: WRIT_BIN, then PATH, then the six locations in order; no pinned path",
    not bad and commands(proj), bad)

# 3: no writ found: exit 0, one stderr line.
t, a, home, proj = machines("none")
shutil.rmtree(a)
r = run_hook(proj, home, hermetic(post(proj)), "/usr/bin:/bin")
lines = [l for l in r.stderr.splitlines() if l.strip()]
chk("3 with no writ found the hook exits 0 and prints one stderr line saying not found, not sealed",
    r.returncode == 0 and len(lines) == 1 and "not found" in lines[0] and "not sealed" in lines[0],
    f"rc {r.returncode}; stderr {r.stderr!r}")

# 4: WRIT_BIN wins over a writ on PATH.
t, a, home, proj = machines("writbin")
wrapper(t / "path/bin/writ", "PATH", home, real=False)
wrapper(t / "chosen-writ", "WRIT_BIN", home)
r = run_hook(proj, home, post(proj), f"{t / 'path/bin'}:/usr/bin:/bin",
             {"WRIT_BIN": str(t / "chosen-writ")})
ran = (home / "ran").read_text() if (home / "ran").exists() else ""
chk("4 WRIT_BIN wins over a writ on PATH", "WRIT_BIN" in ran and "PATH" not in ran,
    f"ran {ran!r}; {r.stdout}{r.stderr}")

sys.exit(1 if fails else 0)
PY
