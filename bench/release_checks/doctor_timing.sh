#!/usr/bin/env bash
# Claim (numbers page, every release note's Numbers section): "`writ doctor` fast
# tier on the writ repository: <N> ms median. The survival tier on the same
# repository: <a> to <b> seconds for a full run."
#
# Measures on a copy of the repository (working tree minus target/ and venvs, with
# .writ and .git), never on the repository itself: a full survival run needs the
# survival cache gone, and nothing here writes to the real .writ. Prints every
# sample, the median, min and max, the binary and its version, and the commit.
#
# Checks (budgets, not the claim's exact range; the range is what it prints):
#   1. fast tier median under 1000 ms
#   2. survival full run max under SURVIVAL_FULL_BUDGET_MS from budgets.env (finding 317:
#      one number for this check and the gate, derived on the freeze store; the file names
#      the store, the median and the evidence. It was 12000 ms at 773 seals in 0.4.7 and
#      5000 ms from sprint 6 to 0.4.6)
#   3. survival cached (nothing changed since the last run, cache served, no audit) median
#      under 1000 ms (the line was called "incremental (cache warm)" through 0.4.6)
#   4. the copy's doctor result equals the repo's (same findings), so the copy is faithful
#   5. survival incremental median under SURVIVAL_INCREMENTAL_BUDGET_MS (budgets.env) in each
#      common shape since the last run (0.4.7, Haris's shapes): I1 one new seal of a small
#      file on an open spec; I2 one new seal of crates/writ-core/src/repo.rs (a line
#      appended); I3 HEAD moved by `git commit --no-verify` adding one line to
#      crates/writ-core/src/doctor.rs, every line kept, no seal
#   Checks 5 and 6 need the copy green after the full runs (otherwise every run is a full
#   audit); a copy that is not green prints a NOTE instead and they are not judged.
#   6. I4 (finding 260): HEAD moved by `git commit --no-verify` cutting the first 300 lines
#      of crates/writ-core/src/repo.rs, which re-audits every spec on that path: the
#      incremental verdict (lost count and survival findings) equals the full run's. Its
#      time is printed, not judged. Fails on 0.4.6 and on f8ddd01 (incremental says green)
#
# Usage: doctor_timing.sh [WRIT_BIN] [SCRATCH_DIR] [REPO_DIR] ; RUNS=5 by default.
#   TIMING_JSON=<path> also writes every sample with its conditions (binary sha256, commit,
#   newest seal, store size in seals, load average 1/5/15, cpu count, date) to that file;
#   default: TEAM_WRIT_DOCS/evidence/0.4.3-doctor-timing/doctor_timing_<sha12>_<UTC>.json
#   beside this repo when that folder's parent exists. TIMING_JSON= (empty) writes nothing.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/_lib.sh"
. "$HERE/budgets.env"
FULL_MS="$SURVIVAL_FULL_BUDGET_MS"; INCR_MS="$SURVIVAL_INCREMENTAL_BUDGET_MS"
ROOT="$(cd "$HERE/../.." && pwd)"
WRIT="$(rc_bin "${1:-$ROOT/target/release/writ}")"
REPO="$(cd "${3:-$ROOT}" && pwd)"
RUNS="${RUNS:-5}"
unset WRIT_AGENT_ID
rc_setup .doctor_timing doctor-timing "${2:-}"

echo "binary: $WRIT ($("$WRIT" --version))"
echo "repo: $REPO at $(git -C "$REPO" rev-parse --short HEAD), runs: $RUNS"
rsync -a --exclude '/target' --exclude '/.venv*' --exclude '/book/book' "$REPO/" "$D/repo/"
cd "$D/repo"
# A copy taken while another writ process is writing can miss an object; retry once.
if ! "$WRIT" doctor --format json 2>/dev/null | python3 -c 'import json,sys; r=json.load(sys.stdin); sys.exit(0 if not any(f.get("check")=="store_integrity" for f in r.get("findings",[])) else 1)'; then
    echo "copy inconsistent (taken mid-write); copying again"
    rsync -a --delete --exclude '/target' --exclude '/.venv*' --exclude '/book/book' "$REPO/" "$D/repo/"
fi

ms() { python3 -c 'import json,sys; print(json.load(sys.stdin)["elapsed_ms"])'; }
stats() { python3 -c '
import statistics,sys
v=[int(x) for x in sys.argv[2:]]
print(f"{sys.argv[1]}: samples {v} median {statistics.median(v):.0f} min {min(v)} max {max(v)}")' "$@"; }
med() { python3 -c 'import statistics,sys; print(int(statistics.median([int(x) for x in sys.argv[1:]])))' "$@"; }
mx() { python3 -c 'import sys; print(max(int(x) for x in sys.argv[1:]))' "$@"; }

fast=(); full=(); incr=(); one=(); two=(); three=()
for _ in $(seq "$RUNS"); do fast+=("$("$WRIT" doctor --format json 2>/dev/null | ms)"); done
for _ in $(seq "$RUNS"); do
    rm -f .writ/survival_cache.json
    full+=("$("$WRIT" doctor --survival --format json 2>/dev/null | ms)")
done
full_head="$("$WRIT" doctor --survival --format json 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin).get("survival",""))')"
echo "survival on the copy after the full runs: $full_head"
for _ in $(seq "$RUNS"); do incr+=("$("$WRIT" doctor --survival --format json 2>/dev/null | ms)"); done
# Check 4 compares the copy with the repo before the I1 runs below add seals to the copy.
kinds() { "$WRIT" doctor --format json 2>/dev/null | python3 -c 'import json,sys; print(sorted((f.get("check"), f.get("severity")) for f in json.load(sys.stdin).get("findings",[])))'; }
copy_kinds="$(kinds)"; repo_kinds="$(cd "$REPO" && kinds)"
# I1 to I3, then I4, on the copy only: each step changes the state, then the run that audits it.
DTA() { WRIT_AGENT_ID=dt-bench "$WRIT" "$@" > /dev/null 2>&1; }
DTA spec add --id dt-incremental --title "doctor_timing incremental" --claim
for i in $(seq "$RUNS"); do
    printf 'doctor_timing incremental %s\n' "$i" > "dt_incremental_$i.txt"
    DTA seal -s "dt I1 $i" --agent dt-bench --spec dt-incremental --paths "dt_incremental_$i.txt"
    one+=("$("$WRIT" doctor --survival --format json 2>/dev/null | ms)")
done
for i in $(seq "$RUNS"); do
    printf '// doctor_timing I2 %s\n' "$i" >> crates/writ-core/src/repo.rs
    DTA seal -s "dt I2 $i" --agent dt-bench --spec dt-incremental --paths crates/writ-core/src/repo.rs
    two+=("$("$WRIT" doctor --survival --format json 2>/dev/null | ms)")
done
for i in $(seq "$RUNS"); do
    printf '// doctor_timing I3 %s\n' "$i" >> crates/writ-core/src/doctor.rs
    git -c user.name=dt -c user.email=dt@localhost commit -q --no-verify -m "dt I3 $i" crates/writ-core/src/doctor.rs
    three+=("$("$WRIT" doctor --survival --format json 2>/dev/null | ms)")
done
# I4: a hand commit cuts 300 lines from repo.rs. Verdict only; time reported.
python3 - <<'CUT'
from pathlib import Path
p = Path("crates/writ-core/src/repo.rs"); t = p.read_text().splitlines(keepends=True)
p.write_text("".join(t[300:]))
CUT
git -c user.name=dt -c user.email=dt@localhost commit -q --no-verify -m "dt I4 cut" crates/writ-core/src/repo.rs
verdict() { python3 -c '
import json,sys
r=json.load(sys.stdin); s=r.get("survival","")
lost=int(s.split("survival red: ")[1].split(" ")[0]) if "survival red: " in s else 0
f=sorted((x["severity"], x["message"]) for x in r.get("findings",[]) if x.get("check")=="survival")
print(json.dumps({"lost": lost, "green": "survival green" in s, "findings": f, "ms": r.get("elapsed_ms")}))'; }
i4_incr="$("$WRIT" doctor --survival --format json 2>/dev/null | verdict)"
rm -f .writ/survival_cache.json .writ/survival_anchor.json
i4_full="$("$WRIT" doctor --survival --format json 2>/dev/null | verdict)"
stats "fast tier ms" "${fast[@]}"
stats "survival full run ms (cache removed each run, total doctor time)" "${full[@]}"
stats "survival cached ms (nothing changed, cache served)" "${incr[@]}"
stats "survival incremental ms, I1 one new seal of a small file" "${one[@]}"
stats "survival incremental ms, I2 one new seal of repo.rs" "${two[@]}"
stats "survival incremental ms, I3 HEAD moved, lines kept" "${three[@]}"
v4() { python3 -c 'import json,sys; r=json.loads(sys.argv[1]); print("lost", r["lost"], "green" if r["green"] else "red", r["ms"], "ms")' "$1"; }
echo "I4 (300 lines cut from repo.rs by a hand commit): incremental $(v4 "$i4_incr"); full $(v4 "$i4_full")"
"$WRIT" doctor --survival 2>/dev/null | tail -1

sha="$(shasum -a 256 "$WRIT" | cut -c1-64)"
EVD="$(cd "$ROOT/.." && pwd)/TEAM_WRIT_DOCS/evidence"
if [ -z "${TIMING_JSON+x}" ] && [ -d "$EVD" ]; then
    mkdir -p "$EVD/0.4.3-doctor-timing"
    TIMING_JSON="$EVD/0.4.3-doctor-timing/doctor_timing_${sha:0:12}_$(date -u +%Y%m%dT%H%M%SZ).json"
fi
if [ -n "${TIMING_JSON:-}" ]; then
    SEALS="$(ls .writ/seals 2>/dev/null | wc -l | tr -d ' ')"
    FJ="$(IFS=,; echo "${fast[*]}")"; UJ="$(IFS=,; echo "${full[*]}")"; IJ="$(IFS=,; echo "${incr[*]}")"; OJ="$(IFS=,; echo "${one[*]}")"; TJ="$(IFS=,; echo "${two[*]}")"; HJ="$(IFS=,; echo "${three[*]}")"
    NEWEST="$("$WRIT" log --all --format json --limit 1 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin)[0]["id"][:12])' 2>/dev/null)"
    python3 - "$TIMING_JSON" <<PY
import json, os, sys, time
d = {"what": "writ doctor timing on an rsync copy of a repository (bench/release_checks/doctor_timing.sh)",
     "date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
     "binary": {"path": "$WRIT", "version": "$("$WRIT" --version)", "sha256": "$sha"},
     "repo": {"path": "$REPO", "commit": "$(git -C "$REPO" rev-parse --short HEAD)", "newest_seal": "$NEWEST", "seals": int("$SEALS" or 0)},
     "load_avg": list(os.getloadavg()), "cpus": os.cpu_count(), "runs": $RUNS,
     "fast_ms": [$FJ], "survival_full_ms": [$UJ], "survival_cached_ms": [$IJ],
     "survival_incremental_i1_ms": [$OJ], "survival_incremental_i2_ms": [$TJ],
     "survival_incremental_i3_ms": [$HJ], "i4_incremental": json.loads(r'''$i4_incr'''), "i4_full": json.loads(r'''$i4_full''')}
json.dump(d, open(sys.argv[1], "w"), indent=2)
print("saved:", sys.argv[1])
PY
fi

echo "findings: copy $copy_kinds, repo $repo_kinds"

chk "1 fast median < 1000 ms ($(med "${fast[@]}"))" '[ "$(med "${fast[@]}")" -lt 1000 ]'
chk "2 survival full max < $FULL_MS ms ($(mx "${full[@]}"))" '[ "$(mx "${full[@]}")" -lt "$FULL_MS" ]'
chk "3 survival cached median < 1000 ms ($(med "${incr[@]}"))" '[ "$(med "${incr[@]}")" -lt 1000 ]'
chk "4 copy doctor findings equal the repo's" '[ "$copy_kinds" = "$repo_kinds" ]'
# The incremental shapes are measurable only from a green state: with no current green
# run every run audits in full. A copy that is not green is reported, not judged.
GREEN=0; case "$full_head" in *"survival green"*) GREEN=1;; esac
[ "$GREEN" = 1 ] || echo "NOTE 5 and 6 not judged: survival on the copy is not green ($full_head)"
[ "$GREEN" = 1 ] && chk "5 survival incremental median < $INCR_MS ms in I1, I2, I3 ($(med "${one[@]}"), $(med "${two[@]}"), $(med "${three[@]}"))" \
    '[ "$(med "${one[@]}")" -lt "$INCR_MS" ] && [ "$(med "${two[@]}")" -lt "$INCR_MS" ] && [ "$(med "${three[@]}")" -lt "$INCR_MS" ]'
[ "$GREEN" = 1 ] && chk "6 I4 (260): the incremental verdict equals the full run's (lost count and survival findings)" \
    'python3 -c "import json,sys; a=json.loads(sys.argv[1]); b=json.loads(sys.argv[2]); sys.exit(0 if (a[\"lost\"], a[\"findings\"]) == (b[\"lost\"], b[\"findings\"]) else 1)" "$i4_incr" "$i4_full"'
exit $fail
