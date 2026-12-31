#!/usr/bin/env bash
# Full-suite test gate (scorecard, permanent from sprint 1).
#
# Passes only when both languages are green with explicit expected failures:
#   Rust:   0 failed; every #[ignore] carries a reason (#[ignore = "..."]).
#   Python: 0 failed, 0 errors, 0 XPASS (xfails are strict=True); skips allowed.
# Writes bench/context/results/test-gate.json for bench/writ-scorecard.sh.
#
# Usage: bench/test-gate.sh
#   Builds target/release/writ and the Python extension from this tree first:
#   the e2e tests prefer target/release/writ and pytest imports whatever writ
#   is installed in the venv, so either could otherwise be stale. Set
#   GATE_SKIP_BUILD=1 only when both were just built from this tree.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO="${CARGO:-$(command -v cargo || echo /Users/agarfield/.cargo/bin/cargo)}"
VENV="${VENV:-$ROOT/.venv311}"
OUT="$ROOT/bench/context/results/test-gate.json"
mkdir -p "$(dirname "$OUT")"
cd "$ROOT"
# shellcheck disable=SC1091
. "$ROOT/bench/release_checks/budgets.env"

# Run from a bare `git archive` (CC's control): no `.writ/` at the root means the
# checks that read "this repo's" store (verify, doctor, survival, hook latency,
# and the context brief) cannot run. They are reported as n/a, counted as
# neither pass nor fail; Rust, the ignored list and Python still decide. In the
# checkout nothing changes.
NO_STORE=0
[[ -d "$ROOT/.writ" ]] || NO_STORE=1

# Identity is scrubbed for the whole gate: the MCP unit tests and the Python
# resolver tests assume no WRIT_AGENT_ID (S.3), and an agent running the gate
# exports its own. Tests that need an identity set it per command.
unset WRIT_AGENT_ID

# Logs kept next to the JSON so a red gate can be diagnosed after the fact.
rust_log="$(dirname "$OUT")/test-gate-rust.log"
py_log="$(dirname "$OUT")/test-gate-python.log"

# shellcheck disable=SC1091
source "$VENV/bin/activate"

build_log="$(dirname "$OUT")/test-gate-build.log"
build_rc=0
if [[ "${GATE_SKIP_BUILD:-0}" != "1" ]]; then
    {
        "$CARGO" build --release -p writ-cli &&
            (cd "$ROOT/crates/writ-py" && PATH="$(dirname "$CARGO"):$PATH" maturin develop --release)
    } >"$build_log" 2>&1 || build_rc=$?
else
    echo "GATE_SKIP_BUILD=1: using existing release binary and Python extension" >"$build_log"
fi

# Finding 185 (retro rule 1): an unformatted tree fails CI, so it fails here first.
fmt_rc=0; "$CARGO" fmt --all -- --check >"$(dirname "$OUT")/test-gate-fmt.log" 2>&1 || fmt_rc=$?
# Finding 185 (retro rule 1): CI has no Windows job; only Release builds Windows,
# after the tag. Type check the tree for x86_64-pc-windows-msvc here (Rust code
# only, C deps stubbed; see bench/windows_check.sh). rc 2 = cannot run here.
win_rc=0; "$ROOT/bench/windows_check.sh" "$(dirname "$OUT")/test-gate-windows.log" || win_rc=$?
# Retro rule 1 (sprint 7, finding 208): the version sites agree with each other
# and with the CHANGELOG's top heading. Always run and reported; a failure is a
# gate problem only under GATE_RELEASE=1 (mid sprint the CHANGELOG heading leads
# the bump). GATE_TAG=vX.Y.Z also checks the committed HEAD against that tag
# name, the same check bench/release_checks/tag_version.sh runs before a push.
tag_log="$(dirname "$OUT")/test-gate-tag-version.log"
tag_rc=0; "$ROOT/bench/release_checks/tag_version.sh" --tree >"$tag_log" 2>&1 || tag_rc=$?
if [[ -n "${GATE_TAG:-}" ]]; then
    "$ROOT/bench/release_checks/tag_version.sh" "$GATE_TAG" HEAD >>"$tag_log" 2>&1 || tag_rc=$?
fi
# --no-fail-fast: without it cargo stops at the first failing test binary and
# the counts silently undercount every binary after it.
"$CARGO" test -p writ-core -p writ-cli -p writ-mcp --no-fail-fast >"$rust_log" 2>&1
rust_rc=$?
# Finding 27 (CC decision 2026-10-05): tests asserting wall-clock bounds are
# #[ignore]d out of the default suite and run here alone, one thread, after
# the parallel suite has finished, so load from other test binaries cannot
# push them over their limits. A failure here is still a gate failure.
timing_log="$(dirname "$OUT")/test-gate-timing.log"
TIMING_TESTS=(
    repo::scale_tests::test_scale_100_specs
    repo::scale_tests::test_scale_500_seals_linear_chain
    repo::scale_tests::test_scale_context_with_many_seals
    repo::scale_tests::test_scale_parallel_specs
    repo::scale_tests::test_scale_many_files_in_single_seal
    repo::chain_tests::test_chain_100_seals_performance
    repo::context_edge_case_tests::test_context_500_seals_all_scopes
)
timing_load="$(uptime | sed -E 's/.*load averages?: *//')"
"$CARGO" test -p writ-core --lib --no-fail-fast -- --ignored --exact --test-threads=1 \
    "${TIMING_TESTS[@]}" >"$timing_log" 2>&1
timing_rc=$?
bare_ignores="$(grep -rnE '#\[ignore\][[:space:]]*$' crates --include='*.rs' | grep -v '^\s*//' || true)"

# Store verify on this repo with the binary the Rust run just built. verify
# exits 1 on any failure; capture it. This repo's three finding 28 blobs are
# the expected outcome, anything else fails the gate.
DOCTOR_BIN="$ROOT/target/release/writ"
verify_rc=0; verify_json=""; survival_json=""; survival_ms=""; survival_rc=""; newest_seal=""
doctor_json=""; doctor_rc=0; doctor_ms=""; safe_hits=""; hook_json=""; hook_rc=0
if [[ $NO_STORE -eq 0 ]]; then
WRIT_BIN="${WRIT:-$ROOT/target/debug/writ}"
verify_rc=0
verify_json="$(python3 "$ROOT/bench/verify_check.py" "$ROOT" --writ "$WRIT_BIN" \
    --allow-missing ae01d21c123e --allow-missing 50ff4a66d3af --allow-missing 80dbd0cf0eac 2>&1)" \
    || verify_rc=$?

# writ doctor on this repo's own store (sprint 3, 0.4.0 exit criterion 4, 5).
# Release binary, exit 0 required with GATE_RELEASE=1 (no red otherwise) (this repo's finding 28 blobs are excused by
# [doctor] allow_missing in .writ/config.toml), wall time median of 5 runs
# against a 300 ms budget. Honesty: the shipped binary and the Python package
# never contain "safe to finish" (the release build carries no test code, so
# the tests asserting its absence do not count). The brief must stay under
# 2 KB and carry a `doctor:` line.
# Survival tier (sprint 4, Aubs negative 4), run FIRST: `writ doctor
# --survival` on this repo, release build, budget SURVIVAL_FULL_BUDGET_MS from
# bench/release_checks/budgets.env (finding 317). The fast doctor below
# then reads the cached result, so on a green store its headline must be the
# green form "fast checks clean; survival green as of <newest seal12>; safe to
# finish" (negative 3, positive case). Once the tier exists the binary may
# carry the phrase; the binary grep is dropped and the headline rule replaces it.
survival_json="$(dirname "$OUT")/test-gate-survival.json"
survival_ms=""
survival_rc=""
newest_seal=""
if "$DOCTOR_BIN" doctor --help 2>/dev/null | grep -q -- "--survival"; then
    survival_t0="$(python3 -c 'import time; print(time.perf_counter())')"
    survival_rc=0
    "$DOCTOR_BIN" doctor --survival --format json >"$survival_json" 2>&1 || survival_rc=$?
    survival_ms="$(python3 -c "import time; print(round((time.perf_counter() - $survival_t0) * 1000))")"
    newest_seal="$("$DOCTOR_BIN" log --all --format json --limit 1 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin)[0]["id"])' 2>/dev/null || true)"
fi
doctor_json="$(dirname "$OUT")/test-gate-doctor.json"
doctor_rc=0
"$DOCTOR_BIN" doctor --format json >"$doctor_json" 2>&1 || doctor_rc=$?
doctor_ms="$(python3 - "$DOCTOR_BIN" "$ROOT" <<'TIMING'
import statistics, subprocess, sys, time
runs = []
for _ in range(5):
    t = time.perf_counter()
    subprocess.run([sys.argv[1], "doctor", "--format", "json"], cwd=sys.argv[2],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    runs.append((time.perf_counter() - t) * 1000)
print(f"{statistics.median(runs):.0f}")
TIMING
)"
safe_hits=""
if [[ -z "$survival_rc" ]]; then  # 0.4.0-style binary without the tier: phrase must not ship
    safe_hits="$(LC_ALL=C grep -l -i "safe to finish" "$DOCTOR_BIN" 2>/dev/null || true)
$(grep -rli "safe to finish" crates/writ-py/python 2>/dev/null || true)"
fi
# Auto seal (sprint 6, 0.4.3, ruling 149): one identity, 50 sequential edits
# through the PostToolUse hook `writ init -y` installs, on a clone of this
# repo, release binary. hook_ms is the hook RETURN time (finding 151): p50 < 150 ms uncontended, max
# < 500 ms. window_ms (edit to seal) is reported, not budgeted. Then 50
# identities x 5 edits concurrently on 1,000 files: every edit sealed by the
# end (a later hook or Stop), hook exit 0, no cross-identity seal. sim.py
# exits 3 when the build installs no PostToolUse hook (pending, not failed).
hook_json="$(dirname "$OUT")/test-gate-hook-latency.json"
hook_rc=0
python3 "$ROOT/bench/fleet/sim.py" --writ "$DOCTOR_BIN" --clone "$ROOT" --agents 1 --edits 50 \
    --sequential --budget-p50-ms 150 --budget-max-ms 500 --json "$hook_json" \
    >"$(dirname "$OUT")/test-gate-hook-latency.txt" 2>&1 || hook_rc=$?
fi
fleet_json="$(dirname "$OUT")/test-gate-fleet.json"
fleet_rc=0
if [[ $hook_rc -ne 3 ]]; then
    python3 "$ROOT/bench/fleet/sim.py" --writ "$DOCTOR_BIN" --agents 50 --edits 5 --files 1000 \
        --json "$fleet_json" >"$(dirname "$OUT")/test-gate-fleet.txt" 2>&1 || fleet_rc=$?
fi
brief_out="$(dirname "$OUT")/test-gate-brief.txt"
if [[ $NO_STORE -eq 0 ]]; then
    "$DOCTOR_BIN" context --format brief >"$brief_out" 2>/dev/null || true
else
    : >"$brief_out"
fi

python -m pytest crates/writ-py/tests bench/test_verify_check.py bench/fleet tools/stranger_kit -q -p no:cacheprovider -rxXf >"$py_log" 2>&1
py_rc=$?

FMT_RC=$fmt_rc WIN_RC=$win_rc TAG_RC=$tag_rc TAG_LOG="$tag_log" BUILD_RC=$build_rc BUILD_LOG="$build_log" \
TIMING_LOG="$timing_log" TIMING_RC=$timing_rc TIMING_LOAD="$timing_load" TIMING_TESTS="${TIMING_TESTS[*]}" \
RUST_LOG="$rust_log" PY_LOG="$py_log" RUST_RC=$rust_rc PY_RC=$py_rc \
VERIFY_JSON="$verify_json" VERIFY_RC=$verify_rc \
SURVIVAL_JSON="$survival_json" SURVIVAL_MS="$survival_ms" SURVIVAL_RC="$survival_rc" NEWEST_SEAL="$newest_seal" \
HOOK_JSON="$hook_json" HOOK_RC=$hook_rc FLEET_JSON="$fleet_json" FLEET_RC=$fleet_rc DOCTOR_JSON="$doctor_json" DOCTOR_RC=$doctor_rc DOCTOR_MS="$doctor_ms" SAFE_HITS="$safe_hits" BRIEF_OUT="$brief_out" \
SURVIVAL_FULL_BUDGET_MS="$SURVIVAL_FULL_BUDGET_MS" NO_STORE=$NO_STORE BARE="$bare_ignores" OUT="$OUT" python3 - <<'PY'
import json, os, re, datetime as dt

rust = open(os.environ["RUST_LOG"]).read()
py = open(os.environ["PY_LOG"]).read()
r = {"passed": 0, "failed": 0, "ignored": 0}
for m in re.finditer(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", rust):
    r["passed"] += int(m[1]); r["failed"] += int(m[2]); r["ignored"] += int(m[3])
tail = py.strip().splitlines()[-1] if py.strip() else ""
p = {k: int(v) for v, k in re.findall(
    r"(\d+) (passed|failed|skipped|xfailed|xpassed|errors?|deselected)", tail)}
p["errors"] = p.pop("error", 0) + p.pop("errors", 0)
bare = [b for b in os.environ["BARE"].splitlines() if b.strip()]
timing_log = open(os.environ["TIMING_LOG"]).read()
timing_expected = os.environ["TIMING_TESTS"].split()
timing = {
    "rc": int(os.environ["TIMING_RC"]),
    "load_at_start": os.environ["TIMING_LOAD"],
    "passed": re.findall(r"^test (\S+) \.\.\. ok", timing_log, re.M),
    "failed": re.findall(r"^test (\S+) \.\.\. FAILED", timing_log, re.M),
}
timing["not_run"] = sorted(set(timing_expected) - set(timing["passed"]) - set(timing["failed"]))
m = re.search(r"finished in ([\d.]+)s", timing_log)
timing["seconds"] = float(m[1]) if m else None
# Every ignored Rust test must be on this list; each names its finding.
EXPECTED_IGNORED = {
    "ignore::tests::repo_level::test_rejected_scope_violation_seal_leaves_object_count_unchanged",  # 17
    "f136_info_note_on_a_committed_spec_survives_the_bound_in_both_tiers",  # 136 info variant (Haris)
    "repo::tests::f222_concurrent_seals_and_updates_lose_no_sealed_by",  # 222: fix built and held out of 0.4.6 (7% over the 50x5 line); remove when 222 proper lands
    # Sprint 8 (0.4.5), assertions before the code (Bri, harness-0-4-5); remove each as it lands.
    # Sprint 12 survival (308): store wide check, run by hand with WRIT_308_STORE=<checkout copy>.
    "convergence::survival::tests::f308_store_additions_match_the_reference",  # needs WRIT_308_STORE, a copy of a real store
}
# Gate checks waiting on an implementation: reported, not failed, and a
# problem once they pass (remove the entry then), like EXPECTED_IGNORED.
PENDING_GATE_CHECKS = {

}
# The timing group is ignored in the default run by design (run above).
EXPECTED_IGNORED |= set(timing_expected)
ignored_tests = set(re.findall(r"^test (\S+) \.\.\. ignored", rust, re.M))
unexpected_ignores = sorted(ignored_tests - EXPECTED_IGNORED)
stale_ignores = sorted(EXPECTED_IGNORED - ignored_tests)
problems = []
if int(os.environ["FMT_RC"]) != 0:
    problems.append("fmt: cargo fmt --all -- --check failed (finding 185), see test-gate-fmt.log")
if int(os.environ["WIN_RC"]) == 1:
    problems.append("windows: cargo check --target x86_64-pc-windows-msvc failed (finding 185), see test-gate-windows.log")
elif int(os.environ["WIN_RC"]) != 0:
    problems.append("windows: cross-check could not run on this machine (no rustup or target), see test-gate-windows.log")
tag_version = {"rc": int(os.environ["TAG_RC"]), "tag": os.environ.get("GATE_TAG") or None,
               "failed": re.findall(r"^FAIL (.*)$", open(os.environ["TAG_LOG"]).read(), re.M)}
if tag_version["rc"] != 0 and os.environ.get("GATE_RELEASE") == "1":
    problems.append(f"tag version: version sites disagree (finding 208, retro rule 1): "
                    f"{tag_version['failed']}, see test-gate-tag-version.log")
if int(os.environ["BUILD_RC"]) != 0:
    problems.append(f"build: release binary or Python extension failed (rc {os.environ['BUILD_RC']}), see {os.environ['BUILD_LOG']}")
if int(os.environ["RUST_RC"]) != 0 or r["failed"]:
    problems.append(f"rust: {r['failed']} failed (rc {os.environ['RUST_RC']})")
if timing["rc"] != 0 or timing["failed"]:
    problems.append(f"timing: {len(timing['failed'])} failed (rc {timing['rc']}, load {timing['load_at_start']}): {timing['failed']}")
if timing["not_run"] and timing["rc"] == 0:
    problems.append(f"timing: expected tests did not run (renamed?): {timing['not_run']}")
if bare:
    problems.append(f"rust: {len(bare)} #[ignore] without a reason")
if unexpected_ignores:
    problems.append(f"rust: ignored tests not on the expected list: {unexpected_ignores}")
if stale_ignores and r["passed"] + r["failed"] == 0:
    stale_ignores = []  # nothing compiled/ran; the rc problem above says why
    problems.append("rust: no test results parsed (build failed?), see test-gate-rust.log")
if stale_ignores:
    problems.append(f"rust: expected-ignored tests no longer ignored (fixed? update list): {stale_ignores}")
for key in ("failed", "errors", "xpassed"):
    if p.get(key):
        problems.append(f"python: {p[key]} {key}")
if int(os.environ["PY_RC"]) not in (0,) and not problems:
    problems.append(f"python: pytest rc {os.environ['PY_RC']}")
NO_STORE = os.environ.get("NO_STORE") == "1"
NA = "n/a: not a writ repository"
try:
    if NO_STORE:
        raise StopIteration
    verify = json.loads(os.environ["VERIFY_JSON"])
    if verify["verdict"] == "FAIL":
        problems.extend(f"verify: {v}" for v in verify["problems"])
except StopIteration:
    verify = {"status": NA}
except json.JSONDecodeError:
    verify = {"verdict": "ERROR", "detail": os.environ["VERIFY_JSON"].strip()[:300]}
    problems.append(f"verify: could not run (rc {os.environ['VERIFY_RC']}): {verify['detail']}")
# Doctor on this repo (exit criterion 4, 5).
DOCTOR_BUDGET_MS = 300
BRIEF_BUDGET_BYTES = 2048
if NO_STORE:
    doctor = {"status": NA, "survival": {"status": NA}, "brief": {"status": NA}}
    pending = []
else:
    doctor = {"rc": int(os.environ["DOCTOR_RC"]), "budget_ms": DOCTOR_BUDGET_MS}
    try:
        d = json.load(open(os.environ["DOCTOR_JSON"]))
        doctor.update(headline=d.get("headline"), tier=d.get("tier"), clean=d.get("clean"),
                      elapsed_ms=d.get("elapsed_ms"),
                      findings=[f"{f['check']}/{f['severity']}: {f['message']}" for f in d.get("findings", [])])
    except (ValueError, OSError):
        doctor["error"] = open(os.environ["DOCTOR_JSON"]).read().strip()[:300]
    doctor["wall_ms_median5"] = int(os.environ["DOCTOR_MS"]) if os.environ["DOCTOR_MS"].isdigit() else None
    # Release (GATE_RELEASE=1): exit 0 required. Mid-sprint the shared tree
    # carries other agents' in-flight work, so yellow is reported, red fails.
    doctor["release_mode"] = os.environ.get("GATE_RELEASE") == "1"
    reds = [f for f in doctor.get("findings", []) if "/red:" in f]
    if doctor.get("error") or (doctor["rc"] != 0 and (doctor["release_mode"] or reds)):
        problems.append(f"doctor: exit {doctor['rc']} on this repo: {doctor.get('findings') or doctor.get('error')}")
    if doctor["wall_ms_median5"] is None or doctor["wall_ms_median5"] > DOCTOR_BUDGET_MS:
        problems.append(f"doctor: {doctor['wall_ms_median5']} ms median wall time, budget {DOCTOR_BUDGET_MS} ms")
    # Finding 317: the same number doctor_timing.sh checks, from bench/release_checks/budgets.env
    # (derived on the freeze store; the file names it). The gate's own run is the full tier.
    SURVIVAL_BUDGET_MS = int(os.environ["SURVIVAL_FULL_BUDGET_MS"])
    survival = {"budget_ms": SURVIVAL_BUDGET_MS}
    if os.environ.get("SURVIVAL_RC", "") == "":
        survival["available"] = False
        if doctor.get("tier") != "fast" or "survival check not available until 0.4.1" not in (doctor.get("headline") or ""):
            problems.append(f"doctor: honesty headline missing tier or survival note: {doctor.get('headline')!r}")
    else:
        survival["available"] = True
        survival["rc"] = int(os.environ["SURVIVAL_RC"])
        survival["wall_ms"] = int(os.environ["SURVIVAL_MS"]) if os.environ["SURVIVAL_MS"].isdigit() else None
        try:
            sv = json.load(open(os.environ["SURVIVAL_JSON"]))
            survival.update(headline=sv.get("headline"), clean=sv.get("clean"),
                            survival_last_green=sv.get("survival_last_green"),
                            findings=[f"{f['check']}/{f['severity']}: {f['message'][:160]}" for f in sv.get("findings", [])])
        except (ValueError, OSError):
            survival["error"] = open(os.environ["SURVIVAL_JSON"]).read().strip()[:300]
        newest = os.environ.get("NEWEST_SEAL", "")
        green = survival.get("survival_last_green") or ""
        head = (survival.get("headline") or "").lower()
        if survival.get("error"):
            problems.append(f"survival: could not run: {survival['error']}")
        elif survival["rc"] != 0 and (doctor["release_mode"] or any("/red:" in f for f in survival.get("findings", []))):
            problems.append(f"survival: exit {survival['rc']} on this repo: {survival.get('findings')}")
        if survival["wall_ms"] is None or survival["wall_ms"] > SURVIVAL_BUDGET_MS:
            problems.append(f"survival: {survival['wall_ms']} ms on this repo, budget {SURVIVAL_BUDGET_MS} ms")
        fast_head = doctor.get("headline") or ""
        survival["fast_headline_after"] = fast_head
        green_now = bool(survival.get("clean") and green and newest[:12] and newest.startswith(green[:12]))
        if green_now and doctor.get("clean"):
            want = f"fast checks clean; survival green as of {newest[:12]}; safe to finish"
            if fast_head != want:
                problems.append(f"survival: green on {newest[:12]} but fast headline is {fast_head!r}, want {want!r}")
        elif "safe to finish" in fast_head.lower() or "safe to finish" in head:
            problems.append(f"honesty: 'safe to finish' without both tiers green on the newest seal "
                            f"({green!r} vs {newest[:12]!r}): {fast_head!r}")
        if doctor["release_mode"] and not green_now:
            problems.append(f"survival: not green on the newest seal in release mode: {survival.get('headline')!r}")
        if "survival_tier" in PENDING_GATE_CHECKS:
            problems.append("gate: survival tier exists now, remove survival_tier from PENDING_GATE_CHECKS")
    doctor["survival"] = survival
    safe_hits = [h for h in os.environ["SAFE_HITS"].splitlines() if h.strip()]
    if safe_hits:
        problems.append(f"honesty: 'safe to finish' present in shipped artifacts: {safe_hits}")
    brief = open(os.environ["BRIEF_OUT"], "rb").read()
    brief_line = next((l for l in brief.decode("utf-8", "replace").splitlines()
                       if l.strip().startswith("doctor:")), None)
    doctor["brief_bytes"] = len(brief)
    doctor["brief_line"] = brief_line
    if len(brief) >= BRIEF_BUDGET_BYTES:
        problems.append(f"brief: {len(brief)} bytes, budget {BRIEF_BUDGET_BYTES}")
    pending = []
    if not survival["available"]:
        if "survival_tier" in PENDING_GATE_CHECKS:
            pending.append("survival_tier")
        else:
            problems.append("survival: `writ doctor --survival` not available in the release build")
    if brief_line is None:
        if "brief_doctor_line" in PENDING_GATE_CHECKS:
            pending.append("brief_doctor_line")
        else:
            problems.append("brief: no doctor: line in context --format brief")
    elif "brief_doctor_line" in PENDING_GATE_CHECKS:
        problems.append("gate: brief_doctor_line passes now, remove it from PENDING_GATE_CHECKS")
if NO_STORE:
    hook = {"status": NA}
    try:
        fleet = json.load(open(os.environ["FLEET_JSON"]))
    except (OSError, json.JSONDecodeError):
        fleet = {}
    hook["fleet_50"] = {k: fleet.get(k) for k in ("hook_ms", "window_ms", "edits", "edits_never_sealed",
                                                   "hook_exit_nonzero", "cross", "store_ok")}
    if int(os.environ["FLEET_RC"]) != 0 or not fleet:
        problems.append(f"fleet: sim.py 50 x 5 failed (rc {os.environ['FLEET_RC']}), see test-gate-fleet.txt")
else:
    hook_rc = int(os.environ["HOOK_RC"])
    hook = {"rc": hook_rc}
    try:
        hook.update(json.load(open(os.environ["HOOK_JSON"])))
    except (OSError, json.JSONDecodeError):
        pass
    if hook_rc == 3:
        if "auto_seal_hook_latency" in PENDING_GATE_CHECKS:
            pending.append("auto_seal_hook_latency")
        else:
            problems.append("hook: the release build installs no PostToolUse hook")
    elif hook_rc != 0:
        problems.append(f"hook: latency over budget or harness error (rc {hook_rc}): "
                        f"{hook.get('over_budget') or 'see test-gate-hook-latency.txt'}")
    else:
        if "auto_seal_hook_latency" in PENDING_GATE_CHECKS:
            problems.append("gate: auto seal hook exists now, remove auto_seal_hook_latency from PENDING_GATE_CHECKS")
        if hook.get("hook_exit_nonzero") or hook.get("cross") or hook.get("edits_never_sealed"):
            problems.append(f"hook: exit nonzero {hook.get('hook_exit_nonzero')}, cross {hook.get('cross')}, "
                            f"never sealed {hook.get('edits_never_sealed')}")
        try:
            fleet = json.load(open(os.environ["FLEET_JSON"]))
        except (OSError, json.JSONDecodeError):
            fleet = {}
        hook["fleet_50"] = {k: fleet.get(k) for k in ("hook_ms", "window_ms", "edits", "edits_never_sealed",
                                                       "hook_exit_nonzero", "cross", "store_ok")}
        if int(os.environ["FLEET_RC"]) != 0 or not fleet:
            problems.append(f"fleet: sim.py 50 x 5 failed (rc {os.environ['FLEET_RC']}), see test-gate-fleet.txt")
        elif fleet.get("edits_never_sealed") or fleet.get("hook_exit_nonzero") or fleet.get("cross") \
                or not fleet.get("store_ok"):
            problems.append(f"fleet: 50 x 5 never sealed {fleet.get('edits_never_sealed')}, exit nonzero "
                            f"{fleet.get('hook_exit_nonzero')}, cross {fleet.get('cross')}, store_ok {fleet.get('store_ok')}")
if not NO_STORE:
    doctor["pending"] = pending
result_failures = re.findall(r"^test (\S+) \.\.\. FAILED", rust, re.M)
# Finding 27 watch list: tests seen failing once under full-suite load and
# passing alone. Still gate failures; labelled so a recurrence is recognised.
# The test_scale_* group asserts wall-clock bounds (repo.rs ~21672-21860) and a
# different one failed per run under load during S.9 (Haris, 2026-10-05).
FLAKY_WATCH = {
    "test_sdk::test_agent_context_manager",  # 27, python
    # The Rust wall-clock group moved to the serial timing step (TIMING_TESTS).
}
result = {
    "captured_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
    "fmt_rc": int(os.environ["FMT_RC"]),
    "windows_check_rc": int(os.environ["WIN_RC"]),
    "tag_version": tag_version,
    "build_rc": int(os.environ["BUILD_RC"]),
    "rust": r, "python": p, "timing": timing, "verify": verify, "doctor": doctor, "hook_latency": hook, "bare_ignores": bare,
    "rust_failures": result_failures,
    "flaky_watch_hits": sorted(
        t for t in FLAKY_WATCH
        if t in result_failures or re.search(rf"^(?:FAILED|ERROR) \S*{re.escape(t.split('::')[-1])}\b", py, re.M)
    ),
    "rust_ignored": sorted(ignored_tests),
    "python_xfails": re.findall(r"^XFAIL (\S+)", py, re.M),
    "python_failures": re.findall(r"^(?:FAILED|ERROR) (\S+)", py, re.M),
    "store_checks": NA if NO_STORE else "ran",
    "passed": not problems, "problems": problems,
}
json.dump(result, open(os.environ["OUT"], "w"), indent=2)
print(json.dumps(result, indent=2))
na = "; store checks n/a: not a writ repository (verify, doctor, survival, hook latency, brief)" if NO_STORE else ""
print(f"gate brief: {'PASS' if not problems else 'FAIL'}; rust {r['passed']}/{r['failed']}/{r['ignored']}; "
      f"python {p.get('passed', 0)} passed {p.get('failed', 0)} failed; {len(problems)} problem(s){na}")
PY
python3 -c "import json,sys; sys.exit(0 if json.load(open('$OUT'))['passed'] else 1)"
