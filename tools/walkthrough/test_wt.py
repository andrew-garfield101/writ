"""Tests for the walkthrough kit: checklists parse and follow the public text
rules, commands are classified the way the sprint 10 decision rules read,
the recorder writes what the scorer reads, and the scorer gives the five
results from files only.

Run: .venv/bin/python -m pytest tools/walkthrough -q (Python 3.9 or later)
"""
from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
import sys
from pathlib import Path

import pytest

KIT = Path(__file__).resolve().parent
sys.path.insert(0, str(KIT))
import wt  # noqa: E402

SCRIPT_IDS = ("S1", "S2", "S3", "S4", "S5")


# ---------------------------------------------------------------------------
# Checklists
# ---------------------------------------------------------------------------

@pytest.mark.parametrize("sid", SCRIPT_IDS)
def test_checklist_has_docs_commands_and_numbered_items(sid):
    cl = wt.parse_checklist(KIT / "checklists" / f"{sid}.md")
    assert cl["docs"] and cl["commands"]
    ids = [it["id"] for it in cl["items"]]
    assert ids == [f"{sid}.{i}" for i in range(1, len(ids) + 1)]
    assert 5 <= len(ids) <= 10


@pytest.mark.parametrize("sid", SCRIPT_IDS)
def test_checklist_public_text_rules(sid):
    """Public text: ASCII only (no emoji, no long dashes) and no hyphen used
    as punctuation between words."""
    text = (KIT / "checklists" / f"{sid}.md").read_text()
    assert all(ord(c) < 128 for c in text), "non ASCII character"
    prose = re.sub(r"`[^`]*`", "", text)
    assert not re.search(r"\w[ \t]+-{1,2}[ \t]+\w", prose), "dash used as punctuation"


def test_readme_public_text_rules():
    text = (KIT / "README.md").read_text()
    assert all(ord(c) < 128 for c in text)
    prose = re.sub(r"```.*?```|`[^`]*`", "", text, flags=re.S)
    assert not re.search(r"\w[ \t]+-{1,2}[ \t]+\w", prose)


# ---------------------------------------------------------------------------
# Command classification
# ---------------------------------------------------------------------------

S1 = wt.parse_checklist(KIT / "checklists" / "S1.md")


def in_script(cmd: str) -> list[bool]:
    return [any(wt.matches(seg, p) for p in S1["commands"]) for seg in wt.segments(cmd)]


@pytest.mark.parametrize("cmd,want", [
    ("writ init -y", [True]),
    ("cd repo && writ init -y", [True, True]),
    ("FOO=1 writ status", [True]),
    ("/opt/homebrew/bin/writ status --format human", [True]),
    ("writ finish -y | tail -5", [True, True]),
    ("writ seal -s 'x'", [False]),
    ("writ init", [False]),
    ("git log --oneline -3; writ spec add foo", [True, False]),
    ("wt agent 'add a readme'", [True]),
])
def test_in_script(cmd, want):
    assert in_script(cmd) == want


@pytest.mark.parametrize("cmd,want", [
    ("writ", True), ("writ --help", True), ("writ doctor -h", True), ("writ help finish", True),
    ("man git", True), ("writ status", False), ("git log -1", False),
])
def test_is_help(cmd, want):
    assert wt.is_help(wt.segments(cmd)[0]) is want


def test_doc_reads_and_named():
    seg = wt.segments("cat ../writ-docs/README.md docs/guide.md src/app.py")[0]
    reads = wt.doc_reads(seg)
    assert reads == ["../writ-docs/README.md", "docs/guide.md"]
    assert wt.doc_named(reads[0], S1["docs"])
    assert not wt.doc_named(reads[1], S1["docs"])
    assert wt.doc_named("/x/writ-docs/getting-started/quickstart.md", S1["docs"])
    assert wt.doc_reads(["Read", "/r/CLAUDE.md"]) == ["/r/CLAUDE.md"]
    # the checklist is a named page (persona S1 run 1 read it first)
    assert wt.doc_named("/run/S1.md", S1["docs"])


def test_kit_commands_are_not_walker_commands():
    assert wt.is_kit(["wt", "expect", "x"])
    assert not wt.is_kit(["wt", "agent", "task"])


# ---------------------------------------------------------------------------
# Recorder
# ---------------------------------------------------------------------------

@pytest.fixture
def out(tmp_path, monkeypatch):
    repo = tmp_path / "repo"
    (repo / "sub").mkdir(parents=True)
    o = tmp_path / "out"
    wt.cmd_start(o, "S1", repo, "tester")
    monkeypatch.setenv("WT_OUT", str(o))
    return o


def test_run_records_rc_output_and_keeps_cwd(out, capsys):
    assert wt.cmd_run(out, "cd sub && echo hi") == 0
    assert wt.cmd_run(out, "pwd; exit 3") == 3
    recs = [json.loads(l) for l in (out / "transcript.jsonl").read_text().splitlines()]
    assert [r["rc"] for r in recs] == [0, 3]
    assert recs[0]["out"] == "hi\n"
    assert recs[1]["out"].strip().endswith("/repo/sub")
    assert "$ pwd; exit 3" in (out / "typescript.txt").read_text()


def test_run_removes_claude_session_variables(out, monkeypatch, capsys):
    monkeypatch.setenv("CLAUDECODE", "1")
    monkeypatch.setenv("CLAUDE_CODE_SESSION_ID", "abc")
    monkeypatch.setenv("WRIT_AGENT_ID", "bri")
    wt.cmd_run(out, 'echo "${CLAUDECODE:-unset} ${CLAUDE_CODE_SESSION_ID:-unset} ${WRIT_AGENT_ID:-unset}"')
    rec = json.loads((out / "transcript.jsonl").read_text().splitlines()[-1])
    assert rec["out"].strip() == "unset unset unset"


def test_run_timeout_is_recorded(out, capsys):
    assert wt.cmd_run(out, "sleep 5", timeout=1) == 124
    rec = json.loads((out / "transcript.jsonl").read_text().splitlines()[-1])
    assert rec["rc"] == "timeout"


def test_note_lines_are_timestamped_and_parse(out):
    line = wt.add_note(out, "expect", "init  will\nwrite a CLAUDE.md")
    assert re.match(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z \[expect\] init will write a CLAUDE.md$", line)
    assert wt.read_notes(out)[0]["text"] == "init will write a CLAUDE.md"


def test_shell_rc_logs_each_command(out):
    """The human form's prompt hook: an interactive bash fed two commands
    writes two transcript records with their exit codes."""
    rc_file = out / "shell.rc"
    rc_file.write_text(wt.SHELL_RC % {"out": str(out), "py": sys.executable,
                                      "wt": str(KIT / "wt.py")})
    env = wt.scrubbed_env({"WT_OUT": str(out), "HOME": str(out)})
    subprocess.run(["bash", "--rcfile", str(rc_file), "-i"], input="echo one\nfalse\nexit\n",
                   text=True, capture_output=True, env=env, cwd=out, timeout=30)
    recs = [json.loads(l) for l in (out / "transcript.jsonl").read_text().splitlines()]
    assert [(r["cmd"], r["rc"]) for r in recs] == [("echo one", 0), ("false", 1)]


def _fake_script_version(monkeypatch, stdout="", stderr="", raises=None):
    """Replace only the `script --version` probe; record what was asked."""
    calls = []

    def fake_run(argv, *a, **k):
        calls.append(list(argv))
        if raises is not None:
            raise raises
        return subprocess.CompletedProcess(argv, 0 if stdout else 1, stdout, stderr)

    monkeypatch.setattr(wt.subprocess, "run", fake_run)
    return calls


def test_shell_argv_uses_script_c_under_util_linux(monkeypatch, tmp_path):
    """Finding 295: util-linux script rejects trailing command arguments
    ("unrecognized option '--rcfile'"); the command goes in one -c string."""
    calls = _fake_script_version(monkeypatch, stdout="script from util-linux 2.39.3\n")
    rc = tmp_path / "my dir" / "shell.rc"
    argv = wt.script_argv(tmp_path / "typescript.txt", rc)
    assert calls == [["script", "--version"]]
    assert argv[:5] == ["script", "-q", "-a", str(tmp_path / "typescript.txt"), "-c"]
    assert len(argv) == 6
    assert shlex.split(argv[5]) == ["bash", "--rcfile", str(rc), "-i"]


def test_shell_argv_keeps_the_bsd_form_on_macos(monkeypatch, tmp_path):
    """BSD script has no --version (usage error on stderr): trailing arguments."""
    _fake_script_version(monkeypatch, stderr="script: illegal option -- -\nusage: script [-adeFkpqr] [-t time] [file [command ...]]\n")
    rc = tmp_path / "shell.rc"
    assert wt.script_argv(tmp_path / "t.txt", rc) == [
        "script", "-q", "-a", str(tmp_path / "t.txt"), "bash", "--rcfile", str(rc), "-i"]


def test_shell_argv_keeps_the_bsd_form_when_script_cannot_be_asked(monkeypatch, tmp_path):
    _fake_script_version(monkeypatch, raises=FileNotFoundError("script"))
    rc = tmp_path / "shell.rc"
    assert wt.script_argv(tmp_path / "t.txt", rc)[4:] == ["bash", "--rcfile", str(rc), "-i"]


def test_import_agent_keeps_calls_outside_the_terminal(out, tmp_path):
    def call(i, name, inp, ts):
        return {"type": "assistant", "timestamp": ts, "message": {"content": [
            {"type": "tool_use", "id": f"t{i}", "name": name, "input": inp}]}}

    def result(i, text, ts):
        return {"type": "user", "timestamp": ts, "message": {"content": [
            {"type": "tool_result", "tool_use_id": f"t{i}", "content": text}]}}
    evs = [call(1, "Bash", {"command": "wt run 'writ init -y'"}, "2026-11-28T10:00:00Z"),
           result(1, "ok", "2026-11-28T10:00:01Z"),
           call(2, "Read", {"file_path": "/d/writ-docs/README.md"}, "2026-11-28T10:00:02Z"),
           result(2, "# writ", "2026-11-28T10:00:03Z"),
           call(3, "Bash", {"command": "writ --help"}, "2026-11-28T10:00:04Z"),
           result(3, "usage", "2026-11-28T10:00:05Z"),
           call(4, "Bash", {"command": "wt expect 'x' && wt step S1.1"}, "2026-11-28T10:00:06Z")]
    j = tmp_path / "persona.jsonl"
    j.write_text("\n".join(json.dumps(e) for e in evs))
    assert wt.cmd_import_agent(out, j) == 2
    recs = [json.loads(l) for l in (out / "transcript.jsonl").read_text().splitlines()]
    assert [(r["tool"], r["cmd"]) for r in recs] == [("Read", "Read /d/writ-docs/README.md"),
                                                    ("Bash", "writ --help")]


# ---------------------------------------------------------------------------
# Scorer
# ---------------------------------------------------------------------------

def write_run(out: Path, notes: list[tuple[str, str, str]], cmds: list[tuple[str, str, int, str]]):
    (out / "notes.md").write_text("".join(f"{t} [{k}] {x}\n" for t, k, x in notes))
    (out / "transcript.jsonl").write_text("".join(json.dumps(
        {"at": t, "end": t, "source": "terminal", "cmd": c, "rc": rc, "out": o}) + "\n"
        for t, c, rc, o in cmds))


def ts(m: int, s: int = 0) -> str:
    return f"2026-11-28T10:{m:02d}:{s:02d}.000Z"


def full_steps(n_items: int, minute: int) -> list[tuple[str, str, str]]:
    return [(ts(minute), "step", f"S1.{i}") for i in range(1, n_items + 1)]


def test_score_five_results(out):
    n = len(S1["items"])
    notes = [
        (ts(0, 30), "expect", "init writes a config file"),
        (ts(1, 30), "surprise", "it edited my CLAUDE.md"),
        (ts(2, 30), "stuck", "not sure how to see what the agent did"),
        (ts(3, 30), "expect", "finish makes one commit"),
        (ts(4, 30), "surprise", "none"),
        (ts(5, 30), "receipt", "Every line the agent wrote made it into the commit."),
    ] + full_steps(n, 12)
    cmds = [(ts(0), "cat writ-docs/README.md", 0, "# writ"),
            (ts(1), "writ init -y", 0, "initialized writ repository in .writ/"),
            (ts(2), "writ --help", 0, "usage"),
            (ts(2, 40), "cat book/concepts/seals.md", 0, ""),
            (ts(3), "writ spec status", 0, ""),
            (ts(4), "writ finish", 0, "committed"),
            (ts(5), "wt step S1.8", 0, "")]
    write_run(out, notes, cmds)
    sc = wt.score(out, first_number=228, evidence="evidence/x")
    assert sc["complete"] and sc["minutes"] == 12.0
    assert [x["why"] for x in sc["stuck"]] == ["help", "note", "doc not named"]
    # cat is a script command; the page it read is not named, so it is a
    # stuck moment (above) and not an off script command.
    assert [x["cmd"] for x in sc["off_script"]] == ["writ --help", "writ spec status"]
    assert sc["receipt_sentence"] == "Every line the agent wrote made it into the commit."
    assert len(sc["findings"]) == 1
    f = sc["findings"][0]
    assert (f["number"], f["expected"], f["cmd"], f["said"]) == (
        228, "init writes a config file", "writ init -y", "initialized writ repository in .writ/")
    assert sc["next_free_number"] == 229
    text = wt.render(sc)
    assert "- **228 (tester, S1 S1.1; `evidence/x`, notes.md line 2, transcript.jsonl line 2): " \
           "it edited my CLAUDE.md**" in text
    assert "Next free number: 229." in text


def test_score_incomplete_and_no_receipt(out):
    write_run(out, full_steps(3, 5), [(ts(0), "writ init -y", 0, "")])
    sc = wt.score(out)
    assert not sc["complete"] and sc["minutes"] is None
    assert sc["missing_items"][0] == "S1.4"
    assert sc["receipt_sentence"] is None
    text = wt.render(sc)
    assert "not complete" in text and "could not say" in text
    assert sc["findings"] == [] and sc["next_free_number"] is None


def test_score_reads_files_only(out):
    """Same files, same score: nothing from the process or the clock."""
    write_run(out, full_steps(len(S1["items"]), 3), [(ts(0), "writ init -y", 0, "")])
    assert wt.score(out) == wt.score(out)


def test_cli_score_writes_score_files(out):
    write_run(out, full_steps(len(S1["items"]), 3), [(ts(0), "writ init -y", 0, "")])
    p = subprocess.run([sys.executable, str(KIT / "wt.py"), "score", str(out), "--first-number", "228"],
                       capture_output=True, text=True)
    assert p.returncode == 0, p.stderr
    assert (out / "score.md").read_text() == p.stdout
    assert json.loads((out / "score.json").read_text())["minutes"] == 3.0
