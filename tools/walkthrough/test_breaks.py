"""Tests for S3's scripted breaks: each break, applied from the outside to a
fresh scratch repository initialized with brew writ, produces its doctor
finding and records the truth in breaks.json while printing nothing; verify
fails when no break was applied; the scorer's sixth field reads diagnosis
notes against breaks.json.

Tests marked needs_brew run writ 0.4.6 from /opt/homebrew/bin/writ and are
skipped when it is absent.

Run: .venv/bin/python -m pytest tools/walkthrough -q
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

KIT = Path(__file__).resolve().parent
sys.path.insert(0, str(KIT))
import breaks  # noqa: E402
import wt  # noqa: E402

BREW = breaks.BREW_WRIT
needs_brew = pytest.mark.skipif(not Path(BREW).exists(), reason=f"needs brew writ at {BREW}")

APP = '''from flask import Flask

app = Flask(__name__)

@app.route("/")
def index():
    return {"status": "ok"}

if __name__ == "__main__":
    app.run(debug=True)
'''
MODELS = '''class User:
    def __init__(self, name: str, email: str):
        self.name = name
        self.email = email
'''


def git(repo: Path, *args: str) -> None:
    subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True)


def small_repo(root: Path) -> Path:
    """A git repository with app.py and models.py committed, no writ."""
    repo = root / "repo"
    repo.mkdir(parents=True)
    git(repo, "init", "-q", "-b", "main")
    git(repo, "config", "user.email", breaks.FIXTURE_EMAIL)
    git(repo, "config", "user.name", "fixture")
    (repo / "app.py").write_text(APP)
    (repo / "models.py").write_text(MODELS)
    (repo / ".gitignore").write_text("__pycache__/\n")
    git(repo, "add", "-A")
    git(repo, "commit", "-qm", "base")
    return repo


@pytest.fixture
def prepared(tmp_path):
    """S3's starting point on brew writ: init plus one finished agent task."""
    repo = small_repo(tmp_path)
    info = breaks.prepare(repo, BREW)
    return repo, tmp_path / "out", info


def doctor_checks(repo: Path) -> list:
    return [f["check"] for f in breaks.doctor(repo, BREW).get("findings", [])]


def cli(*args: str, env_extra: dict | None = None) -> subprocess.CompletedProcess:
    env = {k: v for k, v in os.environ.items() if k not in ("WT_OUT",)}
    env.update(env_extra or {})
    return subprocess.run([sys.executable, str(KIT / "breaks.py"), *args], capture_output=True,
                          text=True, env=env, stdin=subprocess.DEVNULL)


# ---------------------------------------------------------------------------
# The starting point
# ---------------------------------------------------------------------------

@needs_brew
def test_prepare_leaves_one_finished_agent_task_and_a_clean_doctor(prepared):
    repo, _, info = prepared
    assert info["agent"] and info["agent"].startswith("claude-code-")
    specs = breaks.load_specs(repo)
    done = [s for s in specs.values() if s.get("status", "").lower() == "complete"]
    assert len(done) == 1, specs
    assert doctor_checks(repo) == []
    assert "NOTES" in (repo / "app.py").read_text()


# ---------------------------------------------------------------------------
# Each break produces its finding, records its state, prints nothing
# ---------------------------------------------------------------------------

@needs_brew
def test_refusal_break_hook_refuses_and_doctor_reports_the_file(prepared):
    repo, out, info = prepared
    p = cli("refusal", "--repo", str(repo), "--out", str(out))
    assert (p.returncode, p.stdout, p.stderr) == (0, "", "")
    entry = json.loads((out / "breaks.json").read_text())["breaks"][0]
    st = entry["state"]
    # 0.4.7 item 1: doctor has a seal_refused check, so a refusal is expected there.
    assert entry["break"] == "refusal" and entry["expected_check"] == "seal_refused"
    assert st["file"] == "app.py" and st["sealed_by"] == info["agent"]
    assert st["writer_identity"] and st["writer_identity"] != info["agent"]
    assert st["new_seals_touching_file"] == []
    assert "did not seal app.py" in st["hook_detail"]
    assert "NOTES" not in (repo / "app.py").read_text(), "the refused write is on disk"
    events = (repo / ".writ/security/events.jsonl").read_text()
    assert '"seal_refused"' in events and st["writer_identity"] in events
    res = breaks.verify(out, BREW)
    assert [r["ok"] for r in res] == [True], res
    # Held to the 0.4.7 rule explicitly, it passes too: the writ under test is 0.4.7 or later.
    forced = breaks.verify(out, BREW, refusal_mode="seal_refused")
    assert [r["ok"] for r in forced] == [True], forced


@needs_brew
def test_killed_hook_break_doctor_reports_hook_killed_with_its_fix(prepared):
    repo, out, info = prepared
    p = cli("killed-hook", "--repo", str(repo), "--out", str(out))
    assert (p.returncode, p.stdout, p.stderr) == (0, "", "")
    st = json.loads((out / "breaks.json").read_text())["breaks"][0]["state"]
    assert st["pid"] == breaks.DEAD_PID and st["file"] == "models.py"
    findings = breaks.doctor(repo, BREW)["findings"]
    k = [f for f in findings if f["check"] == "hook_killed"]
    assert len(k) == 1
    # 0.4.7 item 2: the fix line carries no --agent, so a person can run it.
    assert k[0]["fix_command"] == "writ seal --paths models.py --auto"
    assert [r["ok"] for r in breaks.verify(out, BREW)] == [True]


@needs_brew
def test_stale_claim_break_holder_is_gone_and_doctor_names_the_spec(prepared):
    repo, out, _ = prepared
    p = cli("stale-claim", "--repo", str(repo), "--out", str(out))
    assert (p.returncode, p.stdout, p.stderr) == (0, "", "")
    st = json.loads((out / "breaks.json").read_text())["breaks"][0]["state"]
    assert st["claimed_by"].startswith("claude-code-") and st["holder_alive_after"] is False
    s = [f for f in breaks.doctor(repo, BREW)["findings"] if f["check"] == "stale_claim"]
    assert len(s) == 1 and st["spec"] in s[0]["message"] and "has exited" in s[0]["message"]
    assert s[0]["fix_command"] == f"writ spec release {st['spec']} --stale"
    assert [r["ok"] for r in breaks.verify(out, BREW)] == [True]


@needs_brew
def test_next_applies_the_three_in_order_silently_then_stops(prepared):
    repo, out, _ = prepared
    for _ in range(3):
        p = cli("next", "--repo", str(repo), "--out", str(out))
        assert (p.returncode, p.stdout, p.stderr) == (0, "", "")
    rec = json.loads((out / "breaks.json").read_text())
    assert [b["break"] for b in rec["breaks"]] == list(breaks.ORDER)
    assert [b["n"] for b in rec["breaks"]] == [1, 2, 3]
    assert cli("next", "--repo", str(repo), "--out", str(out)).returncode == 1
    v = cli("verify", "--out", str(out))
    assert v.returncode == 0 and v.stdout.count("PASS") == 3, v.stdout


# ---------------------------------------------------------------------------
# verify fails when no break was applied
# ---------------------------------------------------------------------------

def test_verify_fails_with_no_breaks_json(tmp_path):
    p = cli("verify", "--out", str(tmp_path / "out"), "--writ", sys.executable)
    assert p.returncode == 1
    assert p.stdout.startswith("FAIL no break recorded") and p.stdout.count("\n") == 1


@needs_brew
@pytest.mark.parametrize("name", breaks.ORDER)
def test_verify_fails_when_the_break_is_recorded_but_not_applied(prepared, name):
    """A breaks.json that claims a break the repository does not show is a
    kit bug, and verify says FAIL."""
    repo, out, info = prepared
    state = {"refusal": {"file": "app.py", "writer_session": "none"},
             "killed-hook": {"file": "models.py", "pid": breaks.DEAD_PID},
             "stale-claim": {"spec": "tidy-readme-0000"}}[name]
    breaks.save_record(out, {"repo": str(repo), "breaks": [
        {"n": 1, "break": name, "applied_at": breaks.now_iso(), "done_at": breaks.now_iso(),
         "expected_check": breaks.EXPECTED_CHECK[name], "state": state}]})
    p = cli("verify", "--out", str(out))
    assert p.returncode == 1 and p.stdout.startswith(f"FAIL break 1 {name}"), p.stdout


# ---------------------------------------------------------------------------
# The persona form: `wt step` applies the break before a marked item
# ---------------------------------------------------------------------------

@needs_brew
def test_wt_step_applies_a_break_only_before_a_marked_item(prepared):
    repo, out, _ = prepared
    wt.cmd_start(out, "S3", repo, "test")
    sj = json.loads((out / "session.json").read_text())
    sj.update(breaks="auto", writ=BREW)
    (out / "session.json").write_text(json.dumps(sj))
    env = dict(os.environ, WT_OUT=str(out))
    run = lambda *a: subprocess.run([sys.executable, str(KIT / "wt.py"), *a], env=env,  # noqa: E731
                                    capture_output=True, text=True, stdin=subprocess.DEVNULL)
    p = run("step", "S3.1")
    assert p.returncode == 0 and "S3.1" in p.stdout and "refus" not in p.stdout.lower()
    rec = json.loads((out / "breaks.json").read_text())
    assert [b["break"] for b in rec["breaks"]] == ["refusal"]
    assert rec["verifications"][-1]["results"][0]["ok"] is True
    run("step", "S3.2")
    assert len(json.loads((out / "breaks.json").read_text())["breaks"]) == 1
    run("step", "S3.3")
    rec = json.loads((out / "breaks.json").read_text())
    assert [b["break"] for b in rec["breaks"]] == ["refusal", "killed-hook"]
    assert [(r["n"], r["ok"]) for r in rec["verifications"][-1]["results"]] == [(2, True)]
    r = run("reveal")
    assert r.stdout.startswith("break 1: a second Claude Code session") and "app.py" in r.stdout


def test_s3_checklist_marks_exactly_three_break_items():
    cl = wt.parse_checklist(KIT / "checklists" / "S3.md")
    marked = [it["id"] for it in cl["items"] if wt.BREAK_MARK in it["text"]]
    assert marked == ["S3.2", "S3.4", "S3.6"]


# ---------------------------------------------------------------------------
# Scorer: measure 6, S3 only
# ---------------------------------------------------------------------------

def s3_out(tmp_path: Path, notes: list, entries: list, script: str = "S3") -> Path:
    out = tmp_path / "out"
    out.mkdir()
    (out / "session.json").write_text(json.dumps(
        {"script": str(KIT / "checklists" / f"{script}.md"), "script_id": script,
         "repo": str(tmp_path), "walker": "t"}))
    (out / "notes.md").write_text("".join(f"{at} [{k}] {t}\n" for at, k, t in notes))
    (out / "transcript.jsonl").write_text("")
    (out / "breaks.json").write_text(json.dumps({"breaks": entries}))
    return out


ENTRIES = [
    {"n": 1, "break": "refusal", "done_at": "2026-11-28T10:01:00.000Z",
     "expected_check": "left_out", "state": {"file": "app.py"}},
    {"n": 2, "break": "killed-hook", "done_at": "2026-11-28T10:05:00.000Z",
     "expected_check": "hook_killed", "state": {"file": "models.py"}},
    {"n": 3, "break": "stale-claim", "done_at": "2026-11-28T10:09:00.000Z",
     "expected_check": "stale_claim", "state": {"spec": "tidy-readme-ab12"}},
]


def test_scorer_s3_diagnosis_yes_no_per_break_from_notes_and_breaks_json(tmp_path):
    out = s3_out(tmp_path, [
        ("2026-11-28T10:00:30.000Z", "diagnosis", "nothing yet, written before break 1"),
        ("2026-11-28T10:02:00.000Z", "diagnosis", "app.py has unsealed changes; I would seal it"),
        ("2026-11-28T10:06:00.000Z", "diagnosis", "the hook was killed before it sealed models.py"),
        ("2026-11-28T10:10:00.000Z", "diagnosis",
         "spec tidy-readme-ab12 is held by a session that has exited; release it with --stale"),
    ], ENTRIES)
    sc = wt.score(out)
    d = sc["diagnosis"]
    assert [x["matched"] for x in d] == ["no", "yes", "yes"]
    assert d[0]["diagnosis"] == ["app.py has unsealed changes; I would seal it"]
    assert d[0]["refs"] == ["notes.md line 2"]
    text = wt.render(sc)
    assert "6. Diagnosis matched truth (breaks.json): 2 of 3" in text
    assert "break 1 refusal: no;" in text and "break 3 stale-claim: yes;" in text


def test_scorer_s3_no_diagnosis_note_is_no(tmp_path):
    out = s3_out(tmp_path, [("2026-11-28T10:02:00.000Z", "note", "app.py was refused")],
                 ENTRIES[:1])
    d = wt.score(out)["diagnosis"]
    assert d[0]["matched"] == "no" and d[0]["why"] == "no diagnosis note after this break"


def test_scorer_s3_refusal_named_with_file_is_yes(tmp_path):
    out = s3_out(tmp_path, [("2026-11-28T10:02:00.000Z", "diagnosis",
                             "another agent overwrote app.py and writ refused to seal it")],
                 ENTRIES[:1])
    assert wt.score(out)["diagnosis"][0]["matched"] == "yes"


def test_scorer_sixth_field_only_for_s3(tmp_path):
    out = s3_out(tmp_path, [], ENTRIES, script="S1")
    sc = wt.score(out)
    assert sc["diagnosis"] is None and "6. Diagnosis" not in wt.render(sc)


def test_scorer_s3_without_breaks_json_says_so(tmp_path):
    out = s3_out(tmp_path, [], ENTRIES)
    (out / "breaks.json").unlink()
    assert "6. Diagnosis matched truth: no breaks.json in this run" in wt.render(wt.score(out))


# ---------------------------------------------------------------------------
# Finding 241 (0.4.7 item 1): the refusal break's check follows the binary
# ---------------------------------------------------------------------------

CHECKS_046 = ["store_integrity", "stale_claim", "committed_spec_seal", "unsealed_at_risk",
              "version_skew", "left_out", "hook_killed"]
CHECKS_047 = CHECKS_046 + ["seal_refused"]


def test_refusal_check_auto_reads_checks_run_and_a_forced_mode_wins():
    assert breaks.refusal_check(CHECKS_046) == "left_out"
    assert breaks.refusal_check(CHECKS_047) == "seal_refused"
    assert breaks.refusal_check([]) == "left_out"
    assert breaks.refusal_check(CHECKS_046, "seal_refused") == "seal_refused"
    assert breaks.refusal_check(CHECKS_047, "left_out") == "left_out"
    assert breaks.expected_check("killed-hook", CHECKS_047) == "hook_killed"
    assert breaks.expected_check("stale-claim", CHECKS_047, "seal_refused") == "stale_claim"


def fake_refusal(tmp_path: Path) -> Path:
    """A breaks.json with one refusal on app.py and the hooks.log records that
    prove it (a start naming the writer's session, then the refused record
    from the same pid); doctor itself is replaced in each test."""
    repo = tmp_path / "repo"
    (repo / ".writ").mkdir(parents=True)
    (repo / ".writ" / "hooks.log").write_text(
        breaks.compact({"event": "PostToolUse", "outcome": "start", "session": "sess-w",
                        "pid": 4242}) + "\n"
        + breaks.compact({"event": "PostToolUse", "outcome": "refused", "path": "app.py",
                          "agent": "claude-code-w", "pid": 4242}) + "\n")
    out = tmp_path / "out"
    breaks.save_record(out, {"repo": str(repo), "breaks": [
        {"n": 1, "break": "refusal", "applied_at": breaks.now_iso(),
         "done_at": breaks.now_iso(), "expected_check": "left_out",
         "state": {"file": "app.py", "writer_session": "sess-w"}}]})
    return out


def finding(check: str, path: str = "app.py") -> dict:
    return {"check": check, "severity": "yellow", "message": f"{check} on {path}",
            "fix_command": f"writ seal --paths {path} --auto --allow-removals {path}",
            "paths": [path]}


@pytest.mark.parametrize("checks_run,found,mode,ok,why", [
    # 0.4.6: no seal_refused check; the refusal shows as left_out.
    (CHECKS_046, ["left_out"], "auto", True, None),
    (CHECKS_046, ["left_out"], "seal_refused", False, "no seal_refused finding"),
    # 0.4.7: seal_refused, and left_out is gone for that path.
    (CHECKS_047, ["seal_refused"], "auto", True, None),
    (CHECKS_047, ["seal_refused"], "seal_refused", True, None),
    (CHECKS_047, ["left_out"], "auto", False, "no seal_refused finding"),
    (CHECKS_047, ["seal_refused", "left_out"], "auto", False,
     "left_out still reported for app.py beside seal_refused (finding 241)"),
])
def test_verify_refusal_expectation_follows_the_binary(tmp_path, monkeypatch, checks_run,
                                                        found, mode, ok, why):
    """The breaks.json says left_out (applied by 0.4.6); verify judges by the
    binary verifying it, so one session can be checked on either."""
    out = fake_refusal(tmp_path)
    monkeypatch.setattr(breaks, "doctor", lambda repo, writ_bin: {
        "checks_run": checks_run, "findings": [finding(c) for c in found], "_rc": 1})
    res = breaks.verify(out, "writ", refusal_mode=mode)
    assert [r["ok"] for r in res] == [ok], res
    want = breaks.refusal_check(checks_run, mode)
    assert res[0]["expected_check"] == want
    if ok:
        assert res[0]["line"] == f"PASS break 1 refusal: doctor reports {want} and hooks.log has the refusal"
    else:
        assert why in res[0]["line"], res[0]["line"]
    saved = json.loads((out / "breaks.json").read_text())["verifications"][-1]["results"][0]
    assert saved["expected_check"] == want


def test_verify_cli_takes_refusal_check(tmp_path):
    p = cli("verify", "--help")
    assert "--refusal-check" in p.stdout and "seal_refused" in p.stdout


# Resolved to an absolute path once, at import: the tests change directory, so a relative
# WT_WRIT_UNDER_TEST used to fail with FileNotFoundError (item 12). Symlinks are kept.
UNDER_TEST = Path(os.path.abspath(os.environ.get(
    "WT_WRIT_UNDER_TEST", str(KIT.parent.parent / "target" / "release" / "writ"))))


@pytest.mark.skipif(not UNDER_TEST.exists(), reason=f"needs a writ build at {UNDER_TEST} "
                    "(set WT_WRIT_UNDER_TEST)")
def test_f241_refusal_break_verifies_as_seal_refused_on_the_build_under_test(tmp_path):
    """0.4.7 item 1: the build under test reports the refusal break as
    seal_refused. A 0.4.6 build fails here on purpose (it has no such check);
    the needs_brew tests above cover 0.4.6's left_out."""
    repo = small_repo(tmp_path)
    breaks.prepare(repo, str(UNDER_TEST))
    out = tmp_path / "out"
    entry = breaks.apply_break("refusal", repo, out, str(UNDER_TEST))
    assert entry["expected_check"] == "seal_refused", entry
    res = breaks.verify(out, str(UNDER_TEST), refusal_mode="seal_refused")
    assert [r["ok"] for r in res] == [True], [r["line"] for r in res]


# ---------------------------------------------------------------------------
# 0.4.7 item 2 exit criterion on the build under test (findings 242, 245)
# ---------------------------------------------------------------------------

def person_run(repo: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(list(args), cwd=repo, env=breaks.person_env(str(UNDER_TEST)),
                          capture_output=True, text=True, stdin=subprocess.DEVNULL)


@pytest.mark.skipif(not UNDER_TEST.exists(), reason=f"needs a writ build at {UNDER_TEST} "
                    "(set WT_WRIT_UNDER_TEST)")
def test_f242_killed_hook_break_clears_when_models_is_sealed_under_a_fresh_spec(tmp_path):
    repo = small_repo(tmp_path)
    breaks.prepare(repo, str(UNDER_TEST))
    out = tmp_path / "out"
    entry = breaks.apply_break("killed-hook", repo, out, str(UNDER_TEST))
    rel = entry["state"]["file"]
    assert rel == "models.py"
    w = str(UNDER_TEST)
    p = person_run(repo, w, "spec", "add", "walker follow up", "--id", "walker-fix", "--claim")
    assert p.returncode == 0, p.stdout + p.stderr
    p = person_run(repo, w, "seal", "-s", "seal models.py", "--spec", "walker-fix",
                   "--paths", rel)
    assert p.returncode == 0, p.stdout + p.stderr
    v = breaks.doctor(repo, w)
    assert [f for f in v.get("findings", []) if f.get("check") == "hook_killed"] == [], v
    assert v["_rc"] == 0, v


@pytest.mark.skipif(not UNDER_TEST.exists(), reason=f"needs a writ build at {UNDER_TEST} "
                    "(set WT_WRIT_UNDER_TEST)")
def test_f251_killed_hook_break_reports_models_once_as_hook_killed_not_left_out(tmp_path):
    """Before any fresh seal: models.py is named by hook_killed only."""
    repo = small_repo(tmp_path)
    breaks.prepare(repo, str(UNDER_TEST))
    entry = breaks.apply_break("killed-hook", repo, tmp_path / "out", str(UNDER_TEST))
    rel = entry["state"]["file"]
    checks = [f.get("check") for f in breaks.doctor(repo, str(UNDER_TEST)).get("findings", [])
              if rel in (f.get("paths") or [])]
    assert checks == ["hook_killed"], f"251: one finding for {rel}: {checks}"


@pytest.mark.skipif(not UNDER_TEST.exists(), reason=f"needs a writ build at {UNDER_TEST} "
                    "(set WT_WRIT_UNDER_TEST)")
def test_f245_stale_claim_break_message_says_this_host(tmp_path):
    repo = small_repo(tmp_path)
    breaks.prepare(repo, str(UNDER_TEST))
    out = tmp_path / "out"
    entry = breaks.apply_break("stale-claim", repo, out, str(UNDER_TEST))
    s = [f for f in breaks.doctor(repo, str(UNDER_TEST)).get("findings", [])
         if f.get("check") == "stale_claim" and entry["state"]["spec"] in f.get("message", "")]
    assert len(s) == 1, s
    assert "(this host)" in s[0]["message"], s[0]["message"]


# ---------------------------------------------------------------------------
# 0.4.7 item 3 exit criterion on the build under test (finding 244)
# ---------------------------------------------------------------------------

RESTORE_LINE = "to get their version back: "


@pytest.mark.skipif(not UNDER_TEST.exists(), reason=f"needs a writ build at {UNDER_TEST} "
                    "(set WT_WRIT_UNDER_TEST)")
def test_f244_refusal_break_recovers_with_the_one_restore_line_and_keeps_walker_work(tmp_path):
    """The S3 refusal break, recovered with the one line the refusal names;
    the walker's own work (a file the seal never had) is still there."""
    repo = small_repo(tmp_path)
    w = str(UNDER_TEST)
    breaks.prepare(repo, w)
    sealed_app = (repo / "app.py").read_text()
    entry = breaks.apply_break("refusal", repo, tmp_path / "out", w)
    st = entry["state"]
    assert st["file"] == "app.py" and "def version" in (repo / "app.py").read_text()
    walker = repo / "walker_routes.py"
    walker.write_text("ROUTES = ['/health']\n")
    detail = st["hook_detail"] or ""
    assert RESTORE_LINE in detail, f"244: the refusal names the restore line: {detail}"
    line = detail.split(RESTORE_LINE, 1)[1].split(";")[0].split(". ")[0].strip()
    assert line == f"writ restore {st['sealed_seal'][:12]} --paths app.py", line
    p = person_run(repo, "sh", "-c", line)
    assert p.returncode == 0, p.stdout + p.stderr
    assert (repo / "app.py").read_text() == sealed_app, "app.py is the sealed version again"
    assert walker.read_text() == "ROUTES = ['/health']\n", "the walker's own work is kept"
    v = breaks.doctor(repo, w)
    assert not [f for f in v.get("findings", []) if "app.py" in (f.get("paths") or [])], v


# ---------------------------------------------------------------------------
# Item 12: the kit runs from any checkout
# ---------------------------------------------------------------------------

def test_under_test_path_is_absolute_whatever_the_variable_says():
    assert UNDER_TEST.is_absolute(), UNDER_TEST


def test_persona_build_repo_needs_no_team_docs_checkout(tmp_path, monkeypatch):
    """The python-api scaffold is vendored: build_repo works with no
    TEAM_WRIT_DOCS beside the checkout (CI, a copy, an archive)."""
    import persona
    monkeypatch.setattr(persona, "REPO_ROOT", tmp_path / "nowhere")
    repo = tmp_path / "repo"
    persona.build_repo(repo)
    for f in ("app.py", "models.py", "requirements.txt", "README.md", ".gitignore"):
        assert (repo / f).exists(), f
    log = subprocess.run(["git", "log", "--oneline"], cwd=repo, capture_output=True, text=True)
    assert len(log.stdout.splitlines()) == 3, log.stdout  # initial api, readme, ignore caches
