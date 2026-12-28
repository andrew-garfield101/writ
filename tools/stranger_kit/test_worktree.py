"""Stranger kit, worktree scenario (0.4.8): a person with writ in a repo makes a
git worktree, an agent style edit there is sealed, and `writ finish` in the main
checkout commits it. No agent is launched; the agent's edit is the PostToolUse
hook writ init registers, fired the way Claude Code fires it, or a hand seal.

Runs on every binary in STRANGER_BINS (colon separated), else
WT_WRIT_UNDER_TEST, else target/release/writ. A binary that has no worktree
support (0.4.7: every command in a worktree says "not a writ repository") gets
each worktree assertion as a strict xfail naming that refusal, so the 0.4.7
result is recorded, not hidden, and a binary that gains support must pass.

The kit uses only what a stranger is told. The README and every `--help` say
nothing about worktrees today (docs gap for the 0.4.8 README change, on Andrew's
word): what a stranger can infer is that the same commands should work in a
worktree of the same repository, so that is what this scenario does.
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

KIT = Path(__file__).resolve().parent
REPO = KIT.parent.parent
SESSION = "44444444-4444-4444-8444-444444444444"


def _bins() -> list[str]:
    for var in ("STRANGER_BINS", "WT_WRIT_UNDER_TEST"):
        v = os.environ.get(var)
        if v:
            return [b for b in v.split(":") if b]
    rel = REPO / "target" / "release" / "writ"
    return [str(rel)] if rel.exists() else []


BINS = _bins() or [None]


class Project:
    """main/ with a.txt and b.txt, `writ init -y`, the init files committed;
    worktrees beside it."""

    def __init__(self, base: Path, writ: str):
        self.base, self.writ_bin = base, writ
        self.home = base / "home"
        self.home.mkdir()
        self.main = base / "main"
        self.main.mkdir()
        self.git(self.main, "init", "-q", "-b", "main")
        # A stranger has a git identity in their config. writ finish reads it
        # from git config only; GIT_AUTHOR_NAME and friends in the
        # environment are not enough for it (git commit takes them).
        self.git(self.main, "config", "user.name", "t")
        self.git(self.main, "config", "user.email", "t@localhost")
        for f, pre in (("a.txt", "a"), ("b.txt", "b")):
            (self.main / f).write_text("".join(f"{pre} {i}\n" for i in range(1, 11)))
        self.git(self.main, "add", "-A")
        self.git(self.main, "commit", "-qm", "base")
        rc, out = self.writ(self.main, "init", "-y")
        assert rc == 0, out
        self.git(self.main, "add", "-A")
        self.git(self.main, "commit", "-qm", "writ init", "--no-verify")

    def env(self, agent: str | None = None, claude: bool = False) -> dict:
        e = {"HOME": str(self.home), "PATH": f"{Path(self.writ_bin).parent}:/usr/bin:/bin",
             "GIT_CONFIG_NOSYSTEM": "1", "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@localhost",
             "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@localhost",
             "WRIT_BIN": self.writ_bin, "TMPDIR": os.environ.get("TMPDIR", "/tmp")}
        if agent:
            e["WRIT_AGENT_ID"] = agent
        if claude:
            e.update(CLAUDECODE="1", CLAUDE_CODE_SESSION_ID=SESSION)
        return e

    def git(self, cwd: Path, *args: str) -> str:
        p = subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", *args],
                           cwd=cwd, env=self.env(), capture_output=True, text=True)
        assert p.returncode == 0, f"git {args}: {p.stdout}{p.stderr}"
        return p.stdout

    def writ(self, cwd: Path, *args: str, agent: str | None = None) -> tuple[int, str]:
        p = subprocess.run([self.writ_bin, *args], cwd=cwd, env=self.env(agent),
                           capture_output=True, text=True, stdin=subprocess.DEVNULL)
        return p.returncode, p.stdout + p.stderr

    def worktree(self, name: str) -> Path:
        self.git(self.main, "worktree", "add", "-q", f"../{name}", "-b", name)
        return self.base / name

    def seals(self) -> list[dict]:
        rc, out = self.writ(self.main, "log", "--all", "--format", "json")
        try:
            return json.loads(out) if rc == 0 else []
        except ValueError:
            return []

    def hook_edit(self, wt: Path, rel: str, text: str) -> None:
        """The agent's Edit: the file changes, then every PostToolUse hook in
        the worktree's .claude/settings.json runs with cwd = the worktree."""
        (wt / rel).write_text(text)
        settings = json.loads((wt / ".claude/settings.json").read_text())
        cmds = [h["command"] for e in settings["hooks"]["PostToolUse"]
                for h in e["hooks"] if "writ" in h["command"]]
        payload = {"session_id": SESSION, "transcript_path": str(self.home / "t.jsonl"),
                   "cwd": str(wt), "hook_event_name": "PostToolUse",
                   "permission_mode": "bypassPermissions", "tool_name": "Edit",
                   "tool_use_id": "toolu_kit_wt",
                   "tool_input": {"file_path": str(wt / rel), "old_string": "x", "new_string": "y"},
                   "tool_response": {"filePath": str(wt / rel), "success": True}}
        for c in cmds:
            subprocess.run(["sh", "-c", c], cwd=wt, env=self.env(claude=True),
                           input=json.dumps(payload), capture_output=True, text=True)

    def hook_stop(self, wt: Path) -> None:
        """The session's turn ends: every Stop hook runs, cwd = the worktree,
        as Claude Code fires it when the agent stops (slice 3 liveness reads
        it: a worktree whose newest record for this session has no Stop,
        SubagentStop or SessionEnd after it is live)."""
        settings = json.loads((wt / ".claude/settings.json").read_text())
        cmds = [h["command"] for e in settings["hooks"].get("Stop", [])
                for h in e["hooks"] if "writ" in h["command"]]
        payload = {"session_id": SESSION, "transcript_path": str(self.home / "t.jsonl"),
                   "cwd": str(wt), "hook_event_name": "Stop", "stop_hook_active": False,
                   "permission_mode": "bypassPermissions"}
        for c in cmds:
            subprocess.run(["sh", "-c", c], cwd=wt, env=self.env(claude=True),
                           input=json.dumps(payload), capture_output=True, text=True)

    def supports_worktrees(self, wt: Path) -> tuple[bool, str]:
        rc, out = self.writ(wt, "status")
        return rc == 0, (out.strip().splitlines() or [""])[0]


@pytest.fixture
def project(tmp_path, request):
    writ_bin = request.param
    if writ_bin is None:
        pytest.skip("no writ binary (set STRANGER_BINS or WT_WRIT_UNDER_TEST)")
    if not os.path.isabs(writ_bin):
        pytest.fail(f"the writ binary must be an absolute path: {writ_bin}")
    return Project(tmp_path, writ_bin)


def xfail_without_support(request, p: Project, wt: Path) -> None:
    ok, first = p.supports_worktrees(wt)
    if not ok:
        request.applymarker(pytest.mark.xfail(
            strict=True, reason=f"no worktree support in this writ (0.4.7 refusal): {first}"))


def seal_and_done(p: Project, wt: Path, agent: str, spec: str, rel: str, text: str,
                  by_hook: bool, stop: bool = True) -> None:
    p.writ(wt, "spec", "add", spec, "--id", spec, "--claim", agent=agent)
    if by_hook:
        p.hook_edit(wt, rel, text)
        if stop:
            p.hook_stop(wt)
    else:
        (wt / rel).write_text(text)
        p.writ(wt, "seal", "-s", f"{spec} edit", "--spec", spec, "--paths", rel, agent=agent)
    p.writ(wt, "spec", "done", spec, "-s", f"{spec} done", agent=agent)


@pytest.mark.parametrize("project", BINS, indirect=True)
def test_writ_works_in_a_worktree_without_a_second_init(project, request):
    p = project
    wt = p.worktree("feat")
    xfail_without_support(request, p, wt)
    rc, out = p.writ(wt, "status")
    assert rc == 0, out
    assert not (wt / ".writ").exists(), "no second store in the worktree"


@pytest.mark.parametrize("project", BINS, indirect=True)
def test_a_hand_seal_in_the_worktree_lands_in_the_projects_store(project, request):
    p = project
    wt = p.worktree("feat")
    xfail_without_support(request, p, wt)
    p.writ(wt, "spec", "add", "feat work", "--id", "feat", "--claim", agent="feat")
    (wt / "a.txt").write_text((wt / "a.txt").read_text() + "feat line 11\n")
    rc, out = p.writ(wt, "seal", "-s", "feat edit", "--spec", "feat", "--paths", "a.txt", agent="feat")
    assert rc == 0, out
    assert any(c.get("path") == "a.txt" for s in p.seals() if s.get("spec_id") == "feat"
               for c in s.get("changes", [])), p.seals()


@pytest.mark.parametrize("project", BINS, indirect=True)
def test_an_agent_edit_in_the_worktree_is_sealed_by_the_hook(project, request):
    p = project
    wt = p.worktree("feat")
    xfail_without_support(request, p, wt)
    before = len(p.seals())
    p.hook_edit(wt, "b.txt", (wt / "b.txt").read_text() + "hook line 11\n")
    new = p.seals()
    assert len(new) > before, "the hook sealed the edit"
    paths = [c.get("path") for s in new for c in s.get("changes", [])]
    assert "b.txt" in paths and not any("feat/" in (x or "") for x in paths), paths


@pytest.mark.parametrize("project", BINS, indirect=True)
def test_status_in_main_shows_the_worktrees_block(project, request):
    p = project
    wt = p.worktree("feat")
    xfail_without_support(request, p, wt)
    seal_and_done(p, wt, "feat", "feat", "a.txt", (p.main / "a.txt").read_text() + "feat 11\n",
                  by_hook=False)
    rc, out = p.writ(p.main, "status", "--format", "human")
    assert rc == 0, out
    assert "── Worktrees" in out and "feat" in out and "ready: 1 done spec(s)" in out, out
    assert "wt-wt-" not in out and "converge-all" not in out, out


def _finish_commits(p: Project, wt: Path, by_hook: bool) -> None:
    seal_and_done(p, wt, "feat", "feat", "a.txt", (p.main / "a.txt").read_text() + "feat 11\n",
                  by_hook=by_hook)
    rc, out = p.writ(p.main, "finish", "-y")
    assert rc == 0, out
    assert p.git(p.main, "show", "HEAD:a.txt").endswith("feat 11\n"), out
    assert "Worktrees:" in out, out
    assert "  ✓ worktree feat (../feat): committed what it sealed (a.txt)" in out, out
    assert "Converged worktree feat (branch feat): seal " in p.git(p.main, "log", "-1", "--format=%B")
    rc, sv = p.writ(p.main, "doctor", "--survival")
    assert "survival green" in sv, sv


@pytest.mark.parametrize("project", BINS, indirect=True)
def test_finish_in_main_commits_a_hand_sealed_worktree_and_survival_is_green(project, request):
    p = project
    wt = p.worktree("feat")
    xfail_without_support(request, p, wt)
    _finish_commits(p, wt, by_hook=False)


@pytest.mark.parametrize("project", BINS, indirect=True)
def test_finish_in_main_commits_a_hook_sealed_worktree_and_survival_is_green(project, request):
    """The stranger's real flow: they claim a spec in the worktree, their agent
    edits there, and the hook seals the edit under that spec (item 3 rule 1,
    finding 297)."""
    p = project
    wt = p.worktree("feat")
    xfail_without_support(request, p, wt)
    _finish_commits(p, wt, by_hook=True)


@pytest.mark.parametrize("project", BINS, indirect=True)
def test_a_removed_worktree_still_lands_from_the_store(project, request):
    p = project
    wt = p.worktree("gone")
    xfail_without_support(request, p, wt)
    seal_and_done(p, wt, "gone", "gone", "b.txt", (p.main / "b.txt").read_text() + "gone 11\n",
                  by_hook=False)
    p.git(p.main, "worktree", "remove", "--force", str(wt))
    rc, out = p.writ(p.main, "finish", "-y")
    assert rc == 0, out
    assert p.git(p.main, "show", "HEAD:b.txt").endswith("gone 11\n"), out
    assert ("  ✓ worktree gone (../gone): its path is gone; committed what it sealed (b.txt); "
            "anything it left unsealed is lost with it") in out, out


LIVE_LINE = ("✗ worktree feat (../feat) is live: agent session " + SESSION[:8]
             + " is still running; finish again after it stops")


@pytest.mark.parametrize("project", BINS, indirect=True)
def test_finish_skips_a_worktree_whose_agent_session_has_not_stopped(project, request):
    """Slice 3 liveness: the agent's session edited in the worktree and has not
    stopped, so finish skips the worktree, names the session, commits nothing
    of it and exits 1; after the session's Stop a second finish commits it."""
    p = project
    wt = p.worktree("feat")
    xfail_without_support(request, p, wt)
    seal_and_done(p, wt, "feat", "feat", "a.txt", (p.main / "a.txt").read_text() + "feat 11\n",
                  by_hook=True, stop=False)
    head = p.git(p.main, "rev-parse", "HEAD")
    rc, out = p.writ(p.main, "finish", "-y")
    assert rc == 1, out
    assert any(l.strip() == LIVE_LINE for l in out.splitlines()), out
    assert not p.git(p.main, "show", "HEAD:a.txt").endswith("feat 11\n"), out
    p.hook_stop(wt)
    rc, out = p.writ(p.main, "finish", "-y")
    assert rc == 0, out
    assert p.git(p.main, "rev-parse", "HEAD") != head, out
    assert p.git(p.main, "show", "HEAD:a.txt").endswith("feat 11\n"), out
    assert "  ✓ worktree feat (../feat): committed what it sealed (a.txt)" in out, out
