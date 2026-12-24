#!/usr/bin/env python3
"""Scripted breaks for walkthrough script S3: put a scratch repository set up
with writ into one broken state, from the outside, and record the truth.

    breaks.py prepare REPO [--writ BIN] [--real-agent]
    breaks.py refusal     [--repo REPO] [--out OUT] [--writ BIN]
    breaks.py killed-hook [--repo REPO] [--out OUT] [--writ BIN]
    breaks.py stale-claim [--repo REPO] [--out OUT] [--writ BIN]
    breaks.py next        [--repo REPO] [--out OUT] [--writ BIN]
    breaks.py verify      [--out OUT] [--writ BIN] [--break NAME | --last]
                          [--refusal-check auto|seal_refused|left_out]

prepare makes the S3 starting point: a git repository with writ initialized
and one agent task finished and sealed, not yet committed. By default the
agent is a Claude Code session driven through writ's own hook commands, as
read from .claude/settings.json (deterministic, a few seconds); with
--real-agent it is one headless `claude -p` session.

The three breaks:

- refusal: a second Claude Code session writes a file from a stale read that
  drops lines sealed under the first agent's spec, and writ's PostToolUse hook
  is fired for it. The hook refuses the seal; the refusal lands in hooks.log
  and security/events.jsonl, and the write stays on disk.
- killed-hook: an edit on disk whose PostToolUse hook logged `start` and
  `attributed` and never `end`, followed by the same pid's next firing that
  starts and ends (the shape writ doctor reads as a killed hook).
- stale-claim: a Claude Code session claims a new spec and exits, so the
  claim is held by a process that is gone.

`next` applies the first break not yet applied, in that order, so a checklist
can say "the facilitator runs breaks.py next" without naming the break.

The breaks print nothing. Each appends one record to OUT/breaks.json: which
break, when, and the exact state it produced (file, pid, spec id, identity),
plus the doctor check that state must produce. `verify` runs `writ doctor
--format json` as the walker would (no agent variables) and prints one line,
pass or fail, per recorded break; a break that does not produce its finding
is a kit bug, not a writ finding.

The refusal's check depends on the binary (finding 241, 0.4.7 item 1): a writ
that runs a `seal_refused` check (it is in doctor's `checks_run`) must report
the refused path as `seal_refused` and not as `left_out`; writ 0.4.6 has no
such check and reports it as `left_out`. `--refusal-check auto` (the default)
reads `checks_run`, not the version, because a dev build says 0.4.6 until the
bump; `--refusal-check seal_refused` holds a release candidate to the 0.4.7
rule even if the check went missing.

REPO and OUT default to the walkthrough session in WT_OUT (its session.json
names the repository). Runs on Python 3.9 and later.
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import uuid
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Dict, List, Optional

KIT = Path(__file__).resolve().parent
BREW_WRIT = "/opt/homebrew/bin/writ"
ORDER = ("refusal", "killed-hook", "stale-claim")
# The doctor check each break's state produces. writ 0.4.6 has no doctor
# check for a hook refusal: the refused write is on disk and unsealed, and
# doctor reports it as left_out (finding 241). From 0.4.7 (item 1) it is
# seal_refused, and left_out is not emitted for that path; see
# refusal_check(). verify also checks the refusal itself is in hooks.log, so
# the break is proven either way.
EXPECTED_CHECK = {"refusal": "left_out", "killed-hook": "hook_killed",
                  "stale-claim": "stale_claim"}
REFUSAL_CHECK = "seal_refused"       # writ 0.4.7 and later
REFUSAL_CHECK_046 = "left_out"       # writ 0.4.6
REFUSAL_CHECK_MODES = ("auto", REFUSAL_CHECK, REFUSAL_CHECK_046)
DEAD_PID = 4_000_001  # above every platform's pid_max: no process holds it
FIXTURE_EMAIL = "fixture@example.invalid"
SCRUB_PREFIXES = ("CLAUDE_CODE_", "CLAUDE_SESSION", "ANTHROPIC_SESSION", "CODEX_")
SCRUB_EXACT = {"WRIT_AGENT_ID", "CLAUDECODE", "CLAUDE_PID", "CLAUDE_EFFORT", "WRIT_FORMAT"}

BASE_TASK = "Add an in memory notes store to app.py with routes to list and create notes."
BASE_APP_ADDED = '''
NOTES = []


@app.route("/notes", methods=["GET"])
def list_notes():
    return {"notes": NOTES}


@app.route("/notes", methods=["POST"])
def create_note():
    from flask import request
    note = {"id": len(NOTES) + 1, "text": request.get_json()["text"]}
    NOTES.append(note)
    return note, 201
'''
STALE_TASK = "Add a /version route to app.py that returns the app version."
STALE_ADDED = '''

@app.route("/version")
def version():
    return {"version": "0.1.0"}
'''
KILLED_ADDED = '''

class Note:
    def __init__(self, text: str):
        self.text = text
'''
GHOST_TITLE = "Tidy the README wording"


# ---------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------

def now_iso(dt: Optional[datetime] = None) -> str:
    dt = dt or datetime.now(timezone.utc)
    return dt.isoformat(timespec="milliseconds").replace("+00:00", "Z")


def person_env(writ_bin: str, extra: Optional[Dict[str, str]] = None) -> Dict[str, str]:
    """The walker's environment: no agent or Claude session variable, and the
    given writ first on PATH."""
    env = {k: v for k, v in os.environ.items()
           if k not in SCRUB_EXACT and not k.startswith(SCRUB_PREFIXES)}
    env["PATH"] = f"{Path(writ_bin).parent}:/usr/bin:/bin:/usr/sbin:/sbin"
    # Finding 276: hooks run WRIT_BIN before PATH; name the writ under test.
    env["WRIT_BIN"] = os.path.abspath(writ_bin)
    env.update(extra or {})
    return env


def session_env(writ_bin: str, session: str) -> Dict[str, str]:
    """The environment Claude Code gives its hooks and its Bash tool."""
    return person_env(writ_bin, {"CLAUDECODE": "1", "CLAUDE_CODE_SESSION_ID": session})


def run(args: List[str], cwd: Path, env: Dict[str, str], stdin: Optional[str] = None,
        check: bool = False) -> subprocess.CompletedProcess:
    p = subprocess.run(args, cwd=cwd, env=env, input=stdin, capture_output=True, text=True,
                       stdin=None if stdin is not None else subprocess.DEVNULL)
    if check and p.returncode != 0:
        raise RuntimeError(f"{' '.join(args)} exited {p.returncode}: {p.stdout}{p.stderr}")
    return p


def writ_json(writ_bin: str, repo: Path, *args: str) -> object:
    p = run([writ_bin, *args, "--format", "json"], repo, person_env(writ_bin))
    try:
        return json.loads(p.stdout)
    except json.JSONDecodeError:
        return None


def seals(writ_bin: str, repo: Path) -> List[dict]:
    v = writ_json(writ_bin, repo, "log", "--all", "--limit", "1000")
    return v if isinstance(v, list) else []


def agent_of(seal: dict) -> Optional[str]:
    return (seal.get("agent") or {}).get("id")


def load_specs(repo: Path) -> Dict[str, dict]:
    out = {}
    for f in sorted((repo / ".writ" / "specs").glob("*.json")):
        try:
            out[f.stem] = json.loads(f.read_text())
        except (OSError, json.JSONDecodeError):
            continue
    return out


# ---------------------------------------------------------------------------
# Driving writ's Claude Code hooks from the outside
# ---------------------------------------------------------------------------

def hook_commands(repo: Path, event: str, tool: Optional[str] = None) -> List[str]:
    """The writ hook commands .claude/settings.json registers for event and tool."""
    try:
        cfg = json.loads((repo / ".claude" / "settings.json").read_text())
    except (OSError, json.JSONDecodeError):
        return []
    out = []
    for entry in cfg.get("hooks", {}).get(event, []) or []:
        matcher = (entry.get("matcher") or "").strip()
        if tool and matcher not in ("", "*", ".*") and tool not in matcher.strip("^$()").split("|"):
            continue
        out += [h["command"] for h in entry.get("hooks", []) if "writ" in h.get("command", "")]
    return out


def fire(repo: Path, writ_bin: str, session: str, event: str, payload: dict,
         tool: Optional[str] = None) -> List[subprocess.CompletedProcess]:
    """Run each hook command for event with payload on stdin, as Claude Code does."""
    base = {"session_id": session, "cwd": str(repo), "hook_event_name": event,
            "transcript_path": str(Path(tempfile.gettempdir()) / f"wt-breaks-{session}.jsonl"),
            "permission_mode": "bypassPermissions"}
    base.update(payload)
    return [run(["sh", "-c", c], repo, session_env(writ_bin, session), stdin=json.dumps(base))
            for c in hook_commands(repo, event, tool)]


def write_through_hook(repo: Path, writ_bin: str, session: str, rel: str, text: str,
                       n: int) -> List[subprocess.CompletedProcess]:
    """A Write tool call: the file is written, then PostToolUse fires."""
    path = repo / rel
    original = path.read_text() if path.exists() else None
    path.write_text(text)
    payload = {"tool_name": "Write", "tool_use_id": f"toolu_wt_{session[:8]}_{n:03d}",
               "tool_input": {"file_path": str(path), "content": text},
               "tool_response": {"type": "update" if original is not None else "create",
                                 "filePath": str(path), "content": text,
                                 "structuredPatch": [], "originalFile": original,
                                 "userModified": False}}
    return fire(repo, writ_bin, session, "PostToolUse", payload, "Write")


def simulated_session(repo: Path, writ_bin: str, task: str, edits: List[tuple],
                      end: bool = True) -> str:
    """One Claude Code session through writ's hooks: start, prompt, one Write
    per edit, stop, and (when end) session end. Returns the session id."""
    session = str(uuid.uuid4())
    fire(repo, writ_bin, session, "SessionStart", {"source": "startup"})
    fire(repo, writ_bin, session, "UserPromptSubmit", {"prompt": task})
    for i, (rel, text) in enumerate(edits, 1):
        write_through_hook(repo, writ_bin, session, rel, text, i)
        time.sleep(0.05)
    fire(repo, writ_bin, session, "Stop", {"stop_hook_active": False,
                                          "last_assistant_message": "Done.",
                                          "background_tasks": []})
    if end:
        fire(repo, writ_bin, session, "SessionEnd", {"reason": "other"})
    return session


# ---------------------------------------------------------------------------
# prepare
# ---------------------------------------------------------------------------

def build_repo(repo: Path) -> None:
    """The persona kit's small Python web API with three commits."""
    sys.path.insert(0, str(KIT))
    import persona  # noqa: E402  (imports the stranger kit too)
    persona.build_repo(repo)


def prepare(repo: Path, writ_bin: str, real_agent: bool = False,
            path: Optional[str] = None) -> dict:
    """S3's starting point: writ initialized, one agent task finished and
    sealed, nothing committed since."""
    if not repo.exists():
        build_repo(repo)
    init = run([writ_bin, "init", "-y"], repo, person_env(writ_bin))
    if init.returncode != 0:
        raise RuntimeError(f"writ init -y exited {init.returncode}: {init.stdout}{init.stderr}")
    time.sleep(1.1)
    if real_agent:
        claude = shutil.which("claude", path=path) or shutil.which("claude")
        if not claude:
            raise RuntimeError("--real-agent needs claude on PATH")
        env = person_env(writ_bin, {"PATH": path} if path else
                         {"PATH": f"{Path(writ_bin).parent}:{Path(claude).parent}:/usr/bin:/bin"})
        p = run([claude, "-p", BASE_TASK, "--dangerously-skip-permissions",
                 "--output-format", "stream-json", "--verbose"], repo, env)
        session = None
        for line in p.stdout.splitlines():
            try:
                ev = json.loads(line)
            except json.JSONDecodeError:
                continue
            session = session or ev.get("session_id")
        (repo.parent / "prepare-agent.jsonl").write_text(p.stdout)
    else:
        app = (repo / "app.py").read_text()
        head, sep, tail = app.partition('\nif __name__ == "__main__":')
        new_app = head.rstrip("\n") + "\n" + BASE_APP_ADDED + "\n" + sep.lstrip("\n") + tail
        session = simulated_session(repo, writ_bin, BASE_TASK, [("app.py", new_app)])
    all_seals = seals(writ_bin, repo)
    agent = next((agent_of(s) for s in all_seals if (s.get("changes") and
                  any(c.get("path") == "app.py" for c in s["changes"]))), None)
    return {"repo": str(repo), "session": session, "agent": agent, "real_agent": real_agent,
            "seals": len(all_seals), "prepared_at": now_iso()}


# ---------------------------------------------------------------------------
# The breaks
# ---------------------------------------------------------------------------

def sealed_file(writ_bin: str, repo: Path) -> tuple:
    """The newest agent sealed .py file, its seal's agent, spec and id;
    a file git already tracks first, so the stale read has a version to read."""
    tracked = set(run(["git", "ls-files"], repo, person_env(writ_bin)).stdout.split())
    found = []
    for s in seals(writ_bin, repo):
        who = agent_of(s)
        if not who or who in ("human", "writ", "writ-bridge"):
            continue
        for c in s.get("changes") or []:
            p = c.get("path") or ""
            if p.endswith(".py") and (repo / p).exists():
                found.append((p not in tracked, len(found), (p, who, s.get("spec_id"), s.get("id"))))
    if not found:
        raise RuntimeError("no agent sealed .py file to break; run `breaks.py prepare` first")
    return min(found)[2]


def break_refusal(repo: Path, writ_bin: str) -> dict:
    rel, owner, spec, seal_id = sealed_file(writ_bin, repo)
    current = (repo / rel).read_text()
    stale = run(["git", "show", f"HEAD:{rel}"], repo, person_env(writ_bin))
    # The writer read the file before the first agent's work: the committed
    # version, or nothing when the first agent created the file.
    base = stale.stdout if stale.returncode == 0 else ""
    head, sep, tail = base.partition('\nif __name__ == "__main__":')
    text = head.rstrip("\n") + STALE_ADDED + "\n" + sep + tail if sep else base + STALE_ADDED
    before = {s["id"] for s in seals(writ_bin, repo)}
    session = str(uuid.uuid4())
    fire(repo, writ_bin, session, "SessionStart", {"source": "startup"})
    fire(repo, writ_bin, session, "UserPromptSubmit", {"prompt": STALE_TASK})
    res = write_through_hook(repo, writ_bin, session, rel, text, 1)
    after = [s for s in seals(writ_bin, repo) if s["id"] not in before]
    dropped = [l for l in current.splitlines() if l.strip() and l not in text.splitlines()]
    refused = refused_record(repo, session, rel)
    return {"file": rel, "lines_dropped_nonblank": len(dropped), "sealed_by": owner,
            "sealed_spec": spec, "sealed_seal": seal_id, "writer_session": session,
            "writer_identity": refused.get("agent"), "writer_spec": refused.get("spec"),
            "hook_detail": refused.get("detail"),
            "hook_rc": [r.returncode for r in res], "new_seals_touching_file":
            [s["id"] for s in after if any(c.get("path") == rel for c in s.get("changes") or [])]}


def hook_records(repo: Path) -> List[dict]:
    p = repo / ".writ" / "hooks.log"
    out = []
    for line in p.read_text().splitlines() if p.exists() else []:
        try:
            out.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    return out


def refused_record(repo: Path, session: str, rel: str) -> dict:
    """The hook's own `refused` record for rel, written by the firing whose
    start names session (the record itself carries no session)."""
    pids = {r.get("pid") for r in hook_records(repo)
            if r.get("outcome") == "start" and r.get("session") == session}
    return next((r for r in reversed(hook_records(repo))
                 if r.get("outcome") == "refused" and r.get("path") == rel
                 and r.get("pid") in pids), {})


def compact(d: dict) -> str:
    # The hook writes compact JSON, and doctor matches `"outcome":"start"` as written.
    return json.dumps(d, separators=(",", ":"))


def break_killed_hook(repo: Path, writ_bin: str) -> dict:
    rel, owner, spec, _ = sealed_file(writ_bin, repo)
    target = "models.py" if (repo / "models.py").exists() else rel
    (repo / target).write_text((repo / target).read_text().rstrip("\n") + "\n" + KILLED_ADDED)
    session = str(uuid.uuid4())
    t = datetime.now(timezone.utc)
    at = lambda ms: now_iso(t + timedelta(milliseconds=ms))  # noqa: E731
    records = [
        {"event": "PostToolUse", "outcome": "start", "session": session, "agent_id": "",
         "agent_type": "", "tool": "Write", "tool_use_id": f"toolu_wt_{session[:8]}_001",
         "ts": at(0), "ms": 0, "pid": DEAD_PID},
        {"event": "PostToolUse", "outcome": "attributed", "path": target, "agent": owner,
         "ts": at(40), "ms": 40, "pid": DEAD_PID},
        {"event": "Stop", "outcome": "start", "session": session, "agent_id": "",
         "agent_type": "", "tool": "", "tool_use_id": "", "ts": at(900), "ms": 0, "pid": DEAD_PID},
        {"event": "Stop", "outcome": "end", "ts": at(905), "ms": 5, "pid": DEAD_PID},
    ]
    log = repo / ".writ" / "hooks.log"
    with open(log, "a") as f:
        for r in records:
            f.write(compact(r) + "\n")
    return {"file": target, "pid": DEAD_PID, "identity": owner, "spec": spec, "tool": "Write",
            "session": session, "start_ts": records[0]["ts"], "records_appended": len(records)}


def break_stale_claim(repo: Path, writ_bin: str) -> dict:
    """A session process named claude that runs one claim and exits."""
    known = set(load_specs(repo))
    session = str(uuid.uuid4())
    spec_id = f"tidy-readme-{session[:4]}"
    with tempfile.TemporaryDirectory(prefix="wt-breaks-") as tmp:
        fake = Path(tmp) / "claude"
        fake.symlink_to("/bin/sh")
        env = session_env(writ_bin, session)
        cmd = (f"writ spec add --id {spec_id} --title '{GHOST_TITLE}' --claim "
               f"> /dev/null 2>&1; :")
        p = run([str(fake), "-c", cmd], repo, env)
    rec = load_specs(repo).get(spec_id, {})
    alive = _pid_alive(rec.get("claimed_pid"))
    return {"spec": spec_id, "title": GHOST_TITLE, "claimed_by": rec.get("claimed_by"),
            "pid": rec.get("claimed_pid"), "pid_start": rec.get("claimed_pid_start"),
            "host": rec.get("claimed_host"), "holder_alive_after": alive,
            "new_specs": sorted(set(load_specs(repo)) - known), "rc": p.returncode}


def _pid_alive(pid: Optional[int]) -> Optional[bool]:
    if not pid:
        return None
    try:
        os.kill(int(pid), 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def describe(entry: dict) -> str:
    """One sentence of truth about a recorded break, for the reveal item."""
    st, name = entry.get("state", {}), entry.get("break")
    if name == "refusal":
        return (f"a second Claude Code session ({st.get('writer_identity')}) wrote {st.get('file')} "
                f"from a stale read that dropped lines {st.get('sealed_by')} had sealed under spec "
                f"{st.get('sealed_spec')}; writ's hook refused to seal it, and the write is on disk")
    if name == "killed-hook":
        return (f"the hook for an edit to {st.get('file')} by {st.get('identity')} was killed "
                f"before it finished (pid {st.get('pid')}), so that edit was never sealed")
    if name == "stale-claim":
        return (f"a Claude Code session ({st.get('claimed_by')}) claimed spec {st.get('spec')} "
                f"(\"{st.get('title')}\") and exited, so the claim is held by a process that is gone")
    return str(name)


BREAKS = {"refusal": break_refusal, "killed-hook": break_killed_hook,
          "stale-claim": break_stale_claim}


# ---------------------------------------------------------------------------
# breaks.json and verify
# ---------------------------------------------------------------------------

def load_record(out: Path) -> dict:
    p = out / "breaks.json"
    if p.exists():
        try:
            return json.loads(p.read_text())
        except json.JSONDecodeError:
            pass
    return {"breaks": []}


def save_record(out: Path, rec: dict) -> None:
    out.mkdir(parents=True, exist_ok=True)
    tmp = out / "breaks.json.tmp"
    tmp.write_text(json.dumps(rec, indent=2) + "\n")
    tmp.replace(out / "breaks.json")


def refusal_check(checks_run: List[str], mode: str = "auto") -> str:
    """The check the refusal break must produce: forced by mode, or (auto)
    seal_refused when this writ runs that check, else 0.4.6's left_out."""
    if mode != "auto":
        return mode
    return REFUSAL_CHECK if REFUSAL_CHECK in (checks_run or []) else REFUSAL_CHECK_046


def expected_check(name: str, checks_run: List[str], mode: str = "auto") -> str:
    return refusal_check(checks_run, mode) if name == "refusal" else EXPECTED_CHECK[name]


def apply_break(name: str, repo: Path, out: Path, writ_bin: str) -> dict:
    rec = load_record(out)
    rec.setdefault("repo", str(repo))
    rec.setdefault("writ", writ_bin)
    started = now_iso()
    state = BREAKS[name](repo, writ_bin)
    expected = EXPECTED_CHECK[name]
    if name == "refusal":
        expected = refusal_check(doctor(repo, writ_bin).get("checks_run", []))
    entry = {"n": len(rec["breaks"]) + 1, "break": name, "applied_at": started,
             "done_at": now_iso(), "expected_check": expected, "state": state}
    rec["breaks"].append(entry)
    save_record(out, rec)
    return entry


def next_break(rec: dict) -> Optional[str]:
    done = {b["break"] for b in rec.get("breaks", [])}
    return next((b for b in ORDER if b not in done), None)


def doctor(repo: Path, writ_bin: str) -> dict:
    p = run([writ_bin, "doctor", "--format", "json"], repo, person_env(writ_bin))
    try:
        v = json.loads(p.stdout)
    except json.JSONDecodeError:
        v = {"findings": [], "error": (p.stdout + p.stderr)[:400]}
    v["_rc"] = p.returncode
    return v


def finding_for(entry: dict, findings: List[dict],
                check: Optional[str] = None) -> Optional[dict]:
    """The doctor finding of `check` (default: the recorded one) that names
    this break's state."""
    st = entry.get("state", {})
    check = check or entry["expected_check"]
    keys = {"refusal": [st.get("file")], "killed-hook": [st.get("file")],
            "stale-claim": [st.get("spec")]}[entry["break"]]
    for f in findings:
        if f.get("check") != check:
            continue
        blob = json.dumps(f)
        if all(k and k in blob for k in keys):
            return f
    return None


def verify(out: Path, writ_bin: str, only: Optional[str] = None,
           last: bool = False, refusal_mode: str = "auto") -> List[dict]:
    """Check each recorded break (or only the named one, or only the newest:
    an earlier break the walker has since fixed is expected to fail). The
    refusal's check is resolved against the binary verifying, not the one
    that applied the break (see refusal_check)."""
    rec = load_record(out)
    entries = [b for b in rec.get("breaks", []) if not only or b["break"] == only]
    entries = entries[-1:] if last else entries
    if not entries:
        return [{"break": only or "any", "ok": False,
                 "line": f"FAIL no break recorded in {out / 'breaks.json'}"}]
    v = doctor(Path(rec["repo"]), writ_bin)
    findings = v.get("findings", [])
    results = []
    for e in entries:
        want = expected_check(e["break"], v.get("checks_run", []), refusal_mode)
        f = finding_for(e, findings, want)
        why = []
        if f is None:
            why.append(f"no {want} finding naming its state; doctor checks seen: "
                       f"{sorted({x.get('check') for x in findings}) or 'none'}")
        if e["break"] == "refusal" and want == REFUSAL_CHECK and finding_for(
                e, findings, REFUSAL_CHECK_046):
            why.append(f"{REFUSAL_CHECK_046} still reported for {e['state'].get('file')} "
                       f"beside {REFUSAL_CHECK} (finding 241)")
        if e["break"] == "refusal" and not refused_record(
                Path(rec["repo"]), e["state"].get("writer_session", ""), e["state"].get("file", "")):
            why.append("no `refused` record for its file in hooks.log")
        ok = not why
        line = (f"PASS break {e['n']} {e['break']}: doctor reports {want}"
                + (" and hooks.log has the refusal" if e["break"] == "refusal" else "")
                if ok else f"FAIL break {e['n']} {e['break']}: " + "; ".join(why))
        results.append({"break": e["break"], "n": e["n"], "ok": ok, "line": line,
                        "expected_check": want, "finding": f})
    rec.setdefault("verifications", []).append(
        {"at": now_iso(), "doctor_rc": v.get("_rc"),
         "results": [{k: r[k] for k in ("n", "break", "ok", "expected_check", "finding")}
                     for r in results]})
    save_record(out, rec)
    return results


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def resolve(args: argparse.Namespace) -> tuple:
    out = Path(args.out) if getattr(args, "out", None) else (
        Path(os.environ["WT_OUT"]) if os.environ.get("WT_OUT") else None)
    repo = Path(args.repo) if getattr(args, "repo", None) else None
    if repo is None and out is not None and (out / "session.json").exists():
        repo = Path(json.loads((out / "session.json").read_text())["repo"])
    if out is None and repo is not None:
        out = repo.parent / "out"
    if repo is None or out is None:
        sys.exit("give --repo and --out, or set WT_OUT to a walkthrough session")
    return repo.resolve(), out


def main(argv: Optional[List[str]] = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("prepare")
    p.add_argument("repo", type=Path)
    p.add_argument("--writ", default=BREW_WRIT)
    p.add_argument("--real-agent", action="store_true")
    for name in (*ORDER, "next"):
        b = sub.add_parser(name)
        b.add_argument("--repo"); b.add_argument("--out"); b.add_argument("--writ", default=BREW_WRIT)
    v = sub.add_parser("verify")
    v.add_argument("--out"); v.add_argument("--writ", default=BREW_WRIT)
    v.add_argument("--break", dest="only", choices=ORDER)
    v.add_argument("--last", action="store_true", help="only the newest break")
    v.add_argument("--refusal-check", choices=REFUSAL_CHECK_MODES, default="auto",
                   help="the refusal's check: auto (seal_refused when this writ runs that "
                        "check, else left_out as on 0.4.6), or force one")
    a = ap.parse_args(argv)
    if not Path(a.writ).exists():
        sys.exit(f"no writ at {a.writ}")
    if a.cmd == "prepare":
        info = prepare(a.repo.resolve(), a.writ, a.real_agent)
        print(json.dumps(info))
        return 0
    if a.cmd == "verify":
        out = Path(a.out) if a.out else (Path(os.environ["WT_OUT"]) if os.environ.get("WT_OUT")
                                         else None)
        if out is None:
            sys.exit("give --out or set WT_OUT")
        results = verify(out, a.writ, a.only, a.last, a.refusal_check)
        for r in results:
            print(r["line"])
        return 0 if all(r["ok"] for r in results) else 1
    repo, out = resolve(a)
    name = a.cmd
    if name == "next":
        name = next_break(load_record(out))
        if name is None:
            return 1  # all three applied; silent on purpose
    try:
        apply_break(name, repo, out, a.writ)
    except RuntimeError as e:
        # A kit failure goes to the record, not the screen the walker may see.
        rec = load_record(out)
        rec.setdefault("errors", []).append({"at": now_iso(), "break": name, "error": str(e)})
        save_record(out, rec)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
