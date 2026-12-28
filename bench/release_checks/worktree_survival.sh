#!/usr/bin/env bash
# Claim (0.4.8, sprint 12 worktree convergence; findings 263, 266, 267, 268;
# proposed note wording, not yet written):
#   "An agent in a git worktree seals into the project's one store without a
#    second init. `writ finish` in the main checkout commits what it sealed,
#    and survival proves the lines arrived, even after the worktree is gone."
#
# Two worktrees of one project, in the two layouts the harnesses use:
#   sib: ../wt-sib on branch wt-sib (git worktree add; Codex, Cursor and
#        Antigravity keep theirs outside the repo, in the home directory)
#   cc:  .claude/worktrees/cc on branch worktree-cc (Claude Code's default)
# sib seals by hand (`writ seal --paths`), cc through the PostToolUse hook from
# the worktree's own .claude/settings.json, cwd = the worktree (Claude Code CLI).
# Each claims its own spec and closes it inside its worktree. cc's worktree is
# then removed (Claude Code and Cursor delete worktrees) BEFORE finish. The main
# checkout finishes, and every line either worktree sealed must be in HEAD.
#
# Design assumptions this check fixes (confirmed by CC 2026-12-23; change the
# check with the design, never loosen it silently):
#   A1 a worktree is recognised from git's common dir; no `.writ/` is created in it
#   A2 seals record paths relative to the worktree root (a.txt, never
#      .claude/worktrees/cc/a.txt) and name the worktree they came from
#   A3 the main checkout's writ ignores .claude/worktrees/** (not its files;
#      status may still name the worktree, finding 301/302)
#   A4 `writ finish` in the main checkout commits done specs sealed in any
#      worktree of the same repository, from the store, so a removed worktree
#      loses nothing
#
# FAILS ON 0.4.7 (4/11) AND ON 0.4.6 (3/11). 0.4.7: checks 1, 3, 4, 5, 7, 8, 9
# fail; 6 passes there since item 19 (263, 266: the main checkout no longer
# lists a nested worktree's files). 0.4.6: also 6 fails. Check 2 passes on both
# only because no command works in a worktree at all; 2, 10 and 11 are guards
# for every version. Passes once sprint 12 items 1 (one discovery
# rule through git's common dir) and the worktree finish land. Not in CI yet.
# Evidence and the 0.4.6 control: TEAM_WRIT_DOCS evidence/0.4.8-worktrees/.
#
# Reading a red check (sprint 12, Bri's review; CC's rulings 2026-12-27):
# - Check 7 requires finish exit 0: a worktree finish skipped exits 1, and
#   with both worktrees clean here nothing should be skipped.
# - Check 9 reads "survival green" from the output, not the exit code alone:
#   doctor's exit code also moves with unrelated yellow findings.
# - Until finding 296 lands, `writ spec done` inside a worktree fails with
#   "not a writ repository", so a red 7 to 9 before then is the setup step,
#   not the fold.
# - cc is one Claude Code session: its claim, its hook edit and its spec done
#   run with that session's environment, so they share one identity (297 was
#   this fixture claiming as one identity and firing the hook as another;
#   withdrawn as a writ bug).
# - The fold lines are pinned in checks 7 and 8 as whole lines of finish's
#   "Worktrees:" block (finding 299): "  ✓ worktree <id> (<dir>): committed
#   what it sealed (<files>)", and for a removed worktree "  ✓ worktree <id>
#   (<dir>): its path is gone; committed what it sealed (<files>); anything it
#   left unsealed is lost with it", which never gets a "can be removed" line and
#   never changes finish's exit code (check 7 still requires 0).
#
# Usage: worktree_survival.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WRIT_BIN WRIT_DIR
rc_setup .worktree_survival worktree-survival "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

WRIT="$WRIT" D="$D" python3 -I - <<'PY'
import json, os, subprocess, sys
from pathlib import Path

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
HOME = D / "home"; HOME.mkdir()
fails = ran = 0
DECLARED = 11
S = "33333333-3333-4333-8333-333333333333"

def chk(name, ok, detail=""):
    global fails, ran
    ran += 1
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:300]}]"))
    fails += 0 if ok else 1

def env(agent=None, claude=False):
    e = {"HOME": str(HOME), "PATH": f"{Path(WRIT).parent}:/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
         "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@localhost",
         "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@localhost"}
    if agent: e["WRIT_AGENT_ID"] = agent
    if claude: e.update(CLAUDECODE="1", CLAUDE_CODE_SESSION_ID=S)
    return e

def sh(cwd, *args, agent=None, claude=False, stdin=None, shell=False):
    p = subprocess.run(args[0] if shell else list(args), cwd=cwd, env=env(agent, claude),
                       input=stdin, capture_output=True, text=True, shell=shell)
    return p.returncode, p.stdout + p.stderr

def w(cwd, *args, agent=None, claude=False):
    return sh(cwd, WRIT, *args, agent=agent, claude=claude)

def seals(cwd):
    rc, out = w(cwd, "log", "--all", "--format", "json")
    try:
        data = json.loads(out)
    except ValueError:
        return []
    items = data if isinstance(data, list) else data.get("seals", [])
    return sorted(items, key=lambda x: x.get("timestamp", ""), reverse=True)  # newest first

def paths_of(seal):
    return [c.get("path") for c in seal.get("changes", [])]

def writ_dirs():
    return sorted(str(p.relative_to(D)) for p in D.rglob(".writ") if p.is_dir() and "home" not in p.parts)

# --- project: main checkout, init -y, init files committed -----------------------
M = D / "main"; M.mkdir()
# A git identity in the repo's own config, as a stranger's repo has. Before
# finding 304 writ finish read only git config, not the GIT_AUTHOR_* variables
# this script also sets; since 304 either is enough, as with git.
for a in (["git", "init", "-q", "-b", "main"], ["git", "config", "user.name", "t"],
          ["git", "config", "user.email", "t@localhost"]):
    sh(M, *a)
(M / "a.txt").write_text("".join(f"line {i}\n" for i in range(1, 11)))
(M / "b.txt").write_text("".join(f"row {i}\n" for i in range(1, 11)))
sh(M, "git add -A && git commit -qm base", shell=True)
rc, out = w(M, "init", "-y")
assert rc == 0, out
sh(M, "git add -A && git commit -qm init --no-verify", shell=True)
sh(M, "git", "worktree", "add", "../wt-sib", "-b", "wt-sib")
sh(M, "git", "worktree", "add", ".claude/worktrees/cc", "-b", "worktree-cc")
SIB, CC = D / "wt-sib", M / ".claude/worktrees/cc"

# 1, 2: recognised without a second init (A1)
rc_sib, out_sib = w(SIB, "status")
rc_cc, out_cc = w(CC, "status")
chk("1 writ status exits 0 in both worktrees with no second init", rc_sib == 0 and rc_cc == 0,
    f"sib rc={rc_sib} {out_sib[:120]!r}; cc rc={rc_cc} {out_cc[:120]!r}")
chk("2 no .writ/ outside the main checkout", writ_dirs() == ["main/.writ"], f"{writ_dirs()}")

# 3: sib seals a hand edit under its own spec, path relative to the worktree (A2)
w(SIB, "spec", "add", "sib work", "--id", "sib", "--claim", agent="sib")
(SIB / "a.txt").write_text((SIB / "a.txt").read_text() + "sib line 11\nsib line 12\n")
rc, out = w(SIB, "seal", "-s", "sib edit", "--spec", "sib", "--paths", "a.txt", agent="sib")
top = (seals(M) or [{}])[0]
chk("3 hand seal in the sibling worktree lands in the main store as a.txt under spec sib",
    rc == 0 and paths_of(top) == ["a.txt"] and top.get("spec_id") == "sib", f"rc={rc} {out[:160]!r} top={paths_of(top)}")

# 4: cc edits through the Claude Code hook, cwd = worktree (A2)
# cc is a Claude Code session: its claim, its edit (the hook) and its spec done
# all run with that session's environment (CLAUDECODE=1, session S), so they
# resolve to one identity, as a stranger's session would.
w(CC, "spec", "add", "cc work", "--id", "cc", "--claim", claude=True)
(CC / "b.txt").write_text((CC / "b.txt").read_text() + "cc row 11\ncc row 12\n")
settings = json.loads((CC / ".claude/settings.json").read_text())
cmds = [h["command"] for e in settings["hooks"]["PostToolUse"] for h in e["hooks"] if "writ" in h["command"]]
payload = {"session_id": S, "transcript_path": str(HOME / "t.jsonl"), "cwd": str(CC),
           "hook_event_name": "PostToolUse", "permission_mode": "bypassPermissions", "tool_name": "Write",
           "tool_input": {"file_path": str(CC / "b.txt"), "content": (CC / "b.txt").read_text()},
           "tool_response": {"type": "update", "filePath": str(CC / "b.txt")}, "tool_use_id": "toolu_wt_cc"}
before = len(seals(M))
for c in cmds:
    sh(CC, c, claude=True, stdin=json.dumps(payload), shell=True)
new = seals(M)
cc_seal = new[0] if len(new) > before else {}
chk("4 hook edit in .claude/worktrees/cc seals b.txt (not .claude/worktrees/cc/b.txt) into the main store",
    paths_of(cc_seal) == ["b.txt"], f"seals {before}->{len(new)} paths={paths_of(cc_seal)}")
chk("5 the hook seal names its worktree (branch worktree-cc) somewhere in the seal record",
    "worktree-cc" in json.dumps(cc_seal), json.dumps(cc_seal)[:200])

# 6: the main checkout does not see the nested worktree's files as its own (A3).
# Status may name the worktree itself (301/302 Worktrees block), so the check is
# on its files, the shape of Bri's 266 guard: none of the worktree's own paths,
# seen from main (.claude/worktrees/cc/<file>), is pending, and untracked_changes
# is empty.
rc, out = w(M, "status", "--format", "json")
try:
    st = json.loads(out)
except ValueError:
    st = {}
cc_files = [l for l in sh(CC, "git", "ls-files")[1].splitlines() if l] + ["b.txt"]
as_main = [f".claude/worktrees/cc/{f}" for f in cc_files]
listed = [p for p in as_main if p in out]
chk("6 main checkout status lists none of the nested worktree's files as its own; untracked_changes is empty",
    rc == 0 and bool(st) and not st.get("untracked_changes") and not listed,
    f"rc={rc} untracked={st.get('untracked_changes')} listed={listed[:5]} {out[:200]!r}")

# close both specs inside their worktrees, remove cc's worktree, finish in main (A4)
w(SIB, "spec", "done", "sib", "-s", "sib done", agent="sib")
w(CC, "spec", "done", "cc", "-s", "cc done", claude=True)
sh(M, "git", "worktree", "remove", "--force", str(CC))
head_before = sh(M, "git", "rev-parse", "HEAD")[1].strip()
rc, out = w(M, "finish", "-y")
head_after = sh(M, "git", "rev-parse", "HEAD")[1].strip()
head_a = sh(M, "git", "show", "HEAD:a.txt")[1]
head_b = sh(M, "git", "show", "HEAD:b.txt")[1]
body = sh(M, "git", "log", "-1", "--format=%B")[1]
# Fold lines (finding 299, finish's Worktrees block), pinned from Bri's
# crates/writ-cli/tests/worktree_fold_cli.rs and Haris's fold-finish-299 wording.
# git's worktree ids: wt-sib and cc. Whole lines, not substrings.
lines = out.splitlines()
SIB_OK = "  ✓ worktree wt-sib (../wt-sib): committed what it sealed (a.txt)"
SIB_DONE = "  · wt-sib converged; the branch and worktree can be removed"
SIB_BODY = "Converged worktree wt-sib (branch wt-sib): seal "
CC_GONE = ("  ✓ worktree cc (.claude/worktrees/cc): its path is gone; committed what it sealed (b.txt); "
           "anything it left unsealed is lost with it")
CC_BODY = "Converged worktree cc (branch worktree-cc): seal "
chk("7 finish in main exits 0, commits the sibling worktree's sealed lines, and names the fold",
    rc == 0 and "sib line 11\nsib line 12\n" in head_a and "Worktrees:" in lines
    and SIB_OK in lines and SIB_DONE in lines and SIB_BODY in body,
    f"finish rc={rc} block={'Worktrees:' in lines} ok line={SIB_OK in lines} done line={SIB_DONE in lines} "
    f"body line={SIB_BODY in body} {out[-300:]!r}")
chk("8 finish in main commits the removed worktree's sealed lines (from the store), says its path is gone, "
    "and never says it can be removed",
    "cc row 11\ncc row 12\n" in head_b and CC_GONE in lines and CC_BODY in body
    and not any("cc converged" in l for l in lines),
    f"HEAD:b.txt tail={head_b[-40:]!r} gone line={CC_GONE in lines} body line={CC_BODY in body} "
    f"removable line={any('cc converged' in l for l in lines)}")
files = sh(M, "git", "show", "--name-only", "--format=", "HEAD")[1]
rc_s, out_s = w(M, "doctor", "--survival")
chk("9 finish made a commit, it holds no .claude/worktrees/ path, and doctor --survival exits 0 saying \"survival green\"",
    head_after != head_before and ".claude/worktrees/" not in files and rc_s == 0
    and "survival green" in out_s,
    f"new commit={head_after != head_before} files={files.split()} survival rc={rc_s} {out_s[:160]!r}")

# guards: must pass on any version
chk("10 git still lists the sibling worktree after finish (writ never removes a worktree)",
    str(SIB) in sh(M, "git", "worktree", "list")[1])
COPY = D / "copy"
sh(D, "rsync -a --exclude .git --exclude .writ --exclude .claude/worktrees main/ copy/", shell=True)
rc, out = w(COPY, "status")
chk("11 a plain copy of the checkout (no .git link to this repo) is not adopted: status fails there",
    rc != 0 and not (COPY / ".writ").exists(), f"rc={rc} {out[:120]!r}")

print(f"{ran - fails}/{DECLARED}" + ("" if ran == DECLARED else f"  ({ran} ran)"))
sys.exit(1 if fails or ran != DECLARED else 0)
PY
