#!/usr/bin/env bash
# Claim (0.4.7 plan, item 1; findings 241 and 247; to become the note sentence):
#   "After a hook refusal on a path that is still unsealed, `writ doctor` reports
#    a `seal_refused` finding (yellow, for the writer or a human) whose fix is the
#    refusal's own line (merge their lines back and seal, or `writ seal
#    --allow-removals` to record the removal on purpose), and no `left_out` for
#    that path. Running that fix clears the finding in one step. A writer whose
#    only seal was refused is not counted as a live claim in the watch line."
#
# The repro shape of evidence/0.4.6-usability/S3-persona-1/probe-241/repro.sh,
# driven by the walkthrough kit (tools/walkthrough/breaks.py): `prepare` makes a
# project where one Claude Code session (writ's own hook commands, read from
# .claude/settings.json and run with `sh -c`) sealed app.py and ended; the
# refusal break is a second session that writes app.py from a stale read that
# drops those lines, and the hook refuses its seal. The break is applied from
# this script's own Python process so the writer's hook claim belongs to a live
# process (as it does under a real Claude Code session), which the watch line
# needs for check 8 to mean anything; check 0 proves that precondition.
#
# FAILS ON 0.4.6 (brew 0.4.6, main 1b806d6): writ 0.4.6 has no seal_refused
# check; doctor reports app.py as left_out with "any agent may run this fix"
# and a fix that is the refused seal, and the watch line counts the writer
# (checks 2 to 8 fail there; check 9, the refusal's own line run as a person, already passes). Passes once item 1 lands.
#
# Usage: doctor_seal_refused.sh [WRIT_BIN] [SCRATCH_DIR]
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
unset WRIT_AGENT_ID CLAUDECODE CLAUDE_CODE_SESSION_ID WRIT_FORMAT WT_OUT
rc_setup .doctor_seal_refused doctor-seal-refused "${2:-}"
echo "binary: $WRIT ($("$WRIT" --version))"

KIT="$ROOT/tools/walkthrough"
python3 "$KIT/breaks.py" prepare "$D/repo" --writ "$WRIT" > "$D/prepare.json" 2>&1 \
    || { echo "FAIL prepare: $(tail -3 "$D/prepare.json")"; exit 1; }

KIT="$KIT" WRIT="$WRIT" D="$D" python3 - <<'PY'
import json, os, subprocess, sys
from pathlib import Path

sys.path.insert(0, os.environ["KIT"])
import breaks  # noqa: E402

WRIT, D = os.environ["WRIT"], Path(os.environ["D"])
REPO, OUT = D / "repo", D / "out"
fails = 0

def chk(name, ok, detail=""):
    global fails
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:500]}]"))
    fails += 0 if ok else 1

def person(*args):
    return subprocess.run(args, cwd=REPO, env=breaks.person_env(WRIT), capture_output=True,
                          text=True, stdin=subprocess.DEVNULL)

def doctor():
    p = person(WRIT, "doctor", "--format", "json")
    try:
        return p.returncode, json.loads(p.stdout)
    except json.JSONDecodeError:
        return p.returncode, {"findings": [], "error": (p.stdout + p.stderr)[:300]}

entry = breaks.apply_break("refusal", REPO, OUT, WRIT)
st = entry["state"]
rel, owner, owner_spec = st["file"], st["sealed_by"], st["sealed_spec"]
writer, detail = st["writer_identity"], st.get("hook_detail") or ""
hook_fix = detail.rsplit("fix: ", 1)[1].strip() if "fix: " in detail else None
print(f"refused: {writer} on {rel} (sealed by {owner}, spec {owner_spec}); hook fix: {hook_fix}")

chk("1 the hook refused the stale write: a refused record in hooks.log, the write on disk",
    bool(writer) and bool(hook_fix) and not st["new_seals_touching_file"], st)

# A person claims work here, as the walker did, so two identities hold claims.
person(WRIT, "spec", "add", "walker work", "--id", "walker", "--claim")
specs = breaks.load_specs(REPO)
wspecs = [s for s in specs.values() if s.get("claimed_by") == writer and s.get("status") != "complete"]
alive = [s for s in wspecs if breaks._pid_alive(s.get("claimed_pid"))]
print(("PASS" if alive else "NOTE") + " 0 precondition: the writer's claim is held by a live "
      "process (check 8 is meaningful only then)")

rc, v = doctor()
fs = v.get("findings", [])
mine = [f for f in fs if rel in (f.get("paths") or [])]
sr = [f for f in mine if f.get("check") == "seal_refused"]
chk("2 one seal_refused finding for the refused path, yellow",
    len(sr) == 1 and sr[0].get("severity") == "yellow",
    f"checks for {rel}: {[f.get('check') for f in mine]}")
f = sr[0] if sr else {}
msg = f.get("message", "")
chk("3 its message names the writer, the owner and the owner's spec, and says merge",
    all(w and w in msg for w in (writer, owner, owner_spec)) and "merge" in msg.lower(), msg)
fix = f.get("fix_command") or ""
chk("4 its fix is the refusal's own line (writ seal ... --allow-removals <path>, as the hook said)",
    fix == hook_fix and f"--allow-removals {rel}" in fix, f"doctor {fix!r} vs hook {hook_fix!r}")
chk("5 who is the writer or a human: fix printed, not for any agent",
    bool(f) and f.get("needs_human") is False and f.get("anyone_may_fix") is False, f)
plain = [x for x in mine if "writ seal" in (x.get("fix_command") or "")
         and "--allow-removals" not in (x.get("fix_command") or "")]
chk("6 no left_out for the path and no finding offers the seal writ refuses",
    not any(x.get("check") == "left_out" for x in mine) and not plain, [x.get("check") for x in mine])
text = person(WRIT, "doctor").stdout
chk("7 human doctor names the refusal (seal_refused, the writer, the --allow-removals fix)",
    "seal_refused" in text and writer in text and f"--allow-removals {rel}" in text, text[:600])
live = [l for l in v.get("info", []) if "live claims" in l]
chk("8 247: the writer whose only seal was refused is not counted in the watch line",
    not any(writer in l for l in live), live)

# Run the fix as a person (the kit's walker environment): doctor's seal_refused fix,
# or on 0.4.6, which prints none, the refusal's own line from the hook.
run_fix = fix or hook_fix  # doctor's fix once item 1 lands; the hook's line on 0.4.6
p = subprocess.run(["sh", "-c", run_fix], cwd=REPO, env=breaks.person_env(WRIT),
                   capture_output=True, text=True, stdin=subprocess.DEVNULL)
rc2, v2 = doctor()
left = [x for x in v2.get("findings", []) if rel in (x.get("paths") or [])]
chk("9 running that fix as a person exits 0 and clears it in one step (no finding names the path)",
    p.returncode == 0 and not left and not any(x.get("check") == "seal_refused"
                                               for x in v2.get("findings", [])),
    f"rc {p.returncode} {(p.stdout + p.stderr)[:300]}; left {[x.get('check') for x in left]}")

sys.exit(1 if fails else 0)
PY
rc=$?
exit $rc
