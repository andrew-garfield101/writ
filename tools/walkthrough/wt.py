#!/usr/bin/env python3
"""Walkthrough kit: record a usability walkthrough of one script and score it.

    wt.py start   OUT --script S1 --repo REPO [--walker NAME]
    wt.py run     CMD            run one command as the walker's terminal, recorded
    wt.py shell                  a recorded interactive shell (the human form)
    wt.py agent   TASK           run one Claude Code agent on TASK, transcript saved
    wt.py expect|surprise|stuck|receipt|note|diagnosis TEXT
    wt.py reveal                 S3: print what each break was (breaks.json)
    wt.py step    ITEM           mark a checklist item done (S1.3)
    wt.py import-agent JSONL     add a persona's tool calls made outside `wt run`
    wt.py score   OUT [--first-number N] [--evidence PATH]

Every command after `start` finds OUT through WT_OUT. The recorder writes
OUT/transcript.jsonl (one record per command: start, end, rc, output),
OUT/typescript.txt (the terminal as the walker saw it) and OUT/notes.md
(one timestamped line per note). The scorer reads only those files and the
script's checklist, and prints the five results of the sprint 10 decision
rules. Python 3.9 or later.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

KIT = Path(__file__).resolve().parent
SCRIPTS = KIT / "checklists"
NOTE_KINDS = ("expect", "surprise", "stuck", "receipt", "note", "step", "diagnosis")
# A checklist item that a facilitator's break comes before (S3). In the
# persona form `wt step` of the item before it applies the break silently.
BREAK_MARK = "breaks.py next"
NOTE_LINE = re.compile(r"^(\S+) \[(\w+)\] (.*)$")
# The same scrub the stranger kit gives its agents: the walker's terminal is
# a person's terminal, so no Claude session variable reaches writ and writ
# resolves the identity it would give a person.
SCRUB_PREFIXES = ("CLAUDE_CODE_", "CLAUDE_SESSION", "ANTHROPIC_SESSION", "CODEX_")
# WRIT_BIN (finding 276): hooks run it before PATH, so an inherited one would
# stand in for the writ the walker's PATH names.
SCRUB_EXACT = {"WRIT_AGENT_ID", "CLAUDECODE", "CLAUDE_PID", "CLAUDE_EFFORT", "WRIT_BIN"}
OUTPUT_KEEP = 20000
READERS = {"cat", "less", "more", "head", "tail", "bat", "open", "sed", "Read", "WebFetch"}
NONE_SURPRISE = re.compile(r"^\s*(none|nothing|no surprise)\b", re.I)


def now_iso() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def parse_iso(s: str) -> float:
    return datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()


def out_dir(explicit: str | None = None) -> Path:
    d = explicit or os.environ.get("WT_OUT")
    if not d:
        sys.exit("WT_OUT is not set; run `wt.py start OUT ...` and export WT_OUT=OUT")
    return Path(d)


def session(out: Path) -> dict:
    p = out / "session.json"
    return json.loads(p.read_text()) if p.exists() else {}


def scrubbed_env(extra: dict | None = None) -> dict:
    env = {k: v for k, v in os.environ.items()
           if k not in SCRUB_EXACT and not k.startswith(SCRUB_PREFIXES)}
    env.update(extra or {})
    return env


# ---------------------------------------------------------------------------
# Checklists
# ---------------------------------------------------------------------------

def parse_checklist(path: Path) -> dict:
    """Sections `## Docs named in this script`, `## Commands in this script`
    (one backticked command per bullet) and `## Checklist` (bullets
    `- [ ] S1.3 text`)."""
    section, docs, commands, items = None, [], [], []
    title = ""
    for line in path.read_text().splitlines():
        if line.startswith("# ") and not title:
            title = line[2:].strip()
        if line.startswith("## "):
            section = line[3:].strip().lower()
            continue
        s = line.strip()
        if not s.startswith("- "):
            continue
        if section == "docs named in this script":
            docs.append(s[2:].strip().strip("`"))
        elif section == "commands in this script":
            m = re.match(r"- `([^`]+)`", s)
            if m:
                commands.append(m.group(1))
        elif section == "checklist":
            m = re.match(r"- \[[ x]\] (S\d\.\d+) (.*)", s)
            if m:
                items.append({"id": m.group(1), "text": m.group(2)})
    # The walker reads the checklist itself; it is always a named page.
    docs.append(path.name)
    return {"id": path.stem, "title": title, "docs": docs, "commands": commands, "items": items}


def checklist_for(script: str) -> Path:
    p = Path(script)
    return p if p.suffix == ".md" and p.exists() else SCRIPTS / f"{script}.md"


# ---------------------------------------------------------------------------
# Command classification
# ---------------------------------------------------------------------------

def segments(cmd: str) -> list[list[str]]:
    """Simple commands of a shell line, split on && || ; | and newlines, with
    leading VAR=value words dropped and program paths reduced to names."""
    lex = shlex.shlex(cmd.replace("\n", " ; "), posix=True, punctuation_chars=";&|")
    lex.whitespace_split = True
    try:
        toks = list(lex)
    except ValueError:
        toks = cmd.split()
    segs, cur = [], []
    for t in toks:
        if t and set(t) <= set(";&|"):
            if cur:
                segs.append(cur)
            cur = []
        else:
            cur.append(t)
    if cur:
        segs.append(cur)
    out = []
    for seg in segs:
        while seg and re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", seg[0]):
            seg = seg[1:]
        if seg:
            out.append([os.path.basename(seg[0])] + seg[1:])
    return out


def matches(seg: list[str], pattern: str) -> bool:
    pat = shlex.split(pattern)
    for i, p in enumerate(pat):
        if p == "...":
            return True
        if i >= len(seg):
            return False
        if not (p.startswith("<") and p.endswith(">")) and seg[i] != p:
            return False
    return True


def is_kit(seg: list[str]) -> bool:
    return seg[0] in ("wt", "wt.py") and not (len(seg) > 1 and seg[1] == "agent")


def is_help(seg: list[str]) -> bool:
    if seg == ["writ"]:
        return True
    if seg[0] == "man":
        return True
    if seg[0] == "writ" and len(seg) > 1 and seg[1] == "help":
        return True
    return "--help" in seg or "-h" in seg


def doc_reads(seg: list[str]) -> list[str]:
    if seg[0] not in READERS:
        return []
    return [a for a in seg[1:] if a.endswith(".md") or a.startswith("http")]


def doc_named(path: str, docs: list[str]) -> bool:
    p = path.rstrip("/")
    return any(p == d or p.endswith("/" + d) for d in docs)


# ---------------------------------------------------------------------------
# Recorder
# ---------------------------------------------------------------------------

def append_jsonl(path: Path, rec: dict) -> None:
    with open(path, "a") as f:
        f.write(json.dumps(rec) + "\n")


def cmd_start(out: Path, script: str, repo: Path, walker: str) -> None:
    cl = checklist_for(script)
    if not cl.exists():
        sys.exit(f"no checklist {cl}")
    out.mkdir(parents=True, exist_ok=True)
    s = {"script": str(cl), "script_id": cl.stem, "repo": str(repo.resolve()),
         "walker": walker, "started": now_iso()}
    (out / "session.json").write_text(json.dumps(s, indent=2))
    (out / "cwd").write_text(str(repo.resolve()))
    for f in ("notes.md", "transcript.jsonl", "typescript.txt"):
        (out / f).touch()
    print(f"export WT_OUT={out}")


def add_note(out: Path, kind: str, text: str) -> str:
    if kind not in NOTE_KINDS:
        sys.exit(f"note kind must be one of {', '.join(NOTE_KINDS)}")
    line = f"{now_iso()} [{kind}] {' '.join(text.split())}"
    with open(out / "notes.md", "a") as f:
        f.write(line + "\n")
    return line


def cmd_run(out: Path, command: str, timeout: int | None = None) -> int:
    """One command in the walker's terminal: a fresh bash in the last
    directory the walker cd'd to, the Claude session variables removed,
    output shown and recorded."""
    cwd_file = out / "cwd"
    cwd = cwd_file.read_text().strip() if cwd_file.exists() else os.getcwd()
    wrapped = f"cd {shlex.quote(cwd)} || exit 97\n{command}\n__rc=$?\npwd > {shlex.quote(str(cwd_file))}\nexit $__rc"
    start = now_iso()
    try:
        p = subprocess.run(["bash", "-c", wrapped], env=scrubbed_env(), capture_output=True,
                           text=True, stdin=subprocess.DEVNULL, timeout=timeout)
        rc, text = p.returncode, p.stdout + p.stderr
    except subprocess.TimeoutExpired as e:
        rc = "timeout"
        text = ((e.stdout or b"").decode(errors="replace") if isinstance(e.stdout, bytes)
                else (e.stdout or "")) + f"\n(wt: killed after {timeout} s)"
    append_jsonl(out / "transcript.jsonl", {
        "at": start, "end": now_iso(), "source": "terminal", "cwd": cwd, "cmd": command,
        "rc": rc, "out": text[:OUTPUT_KEEP], "out_truncated": len(text) > OUTPUT_KEEP})
    with open(out / "typescript.txt", "a") as f:
        f.write(f"[{start}] {cwd}$ {command}\n{text}")
        if text and not text.endswith("\n"):
            f.write("\n")
        f.write(f"[rc {rc}]\n")
    sys.stdout.write(text)
    return rc if isinstance(rc, int) else 124


def cmd_agent(out: Path, task: str, timeout: int) -> int:
    """One Claude Code agent, headless, in the walker's current directory,
    with the person's environment (no session variables). The stream is
    saved as OUT/agent-N.jsonl and the agent's final answer printed."""
    n = len(list(out.glob("agent-*.jsonl"))) + 1
    cwd_file = out / "cwd"
    cwd = cwd_file.read_text().strip() if cwd_file.exists() else os.getcwd()
    stream = out / f"agent-{n}.jsonl"
    start = now_iso()
    argv = ["claude", "-p", task, "--dangerously-skip-permissions",
            "--output-format", "stream-json", "--verbose"]
    with open(stream, "w") as so, open(out / f"agent-{n}.stderr", "w") as se:
        try:
            p = subprocess.run(argv, cwd=cwd, env=scrubbed_env(), stdout=so, stderr=se,
                               stdin=subprocess.DEVNULL, timeout=timeout)
            rc = p.returncode
        except subprocess.TimeoutExpired:
            rc = "timeout"
    result = ""
    for line in stream.read_text(errors="replace").splitlines():
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if ev.get("type") == "result":
            result = str(ev.get("result", ""))
    text = f"agent {n} exited rc {rc}; transcript {stream}\n{result}\n"
    append_jsonl(out / "transcript.jsonl", {
        "at": start, "end": now_iso(), "source": "terminal", "cwd": cwd,
        "cmd": f"wt agent {shlex.quote(task)}", "rc": rc, "out": text[:OUTPUT_KEEP],
        "out_truncated": len(text) > OUTPUT_KEEP})
    with open(out / "typescript.txt", "a") as f:
        f.write(f"[{start}] {cwd}$ wt agent {shlex.quote(task)}\n{text}[rc {rc}]\n")
    sys.stdout.write(text)
    return rc if isinstance(rc, int) else 124


SHELL_RC = r'''
[ -f ~/.bashrc ] && . ~/.bashrc
export WT_OUT=%(out)s
__wt_start=""
__wt_cmd=""
__wt_debug() { [ -z "$__wt_start" ] && [ "$BASH_COMMAND" != "__wt_prompt" ] && {
  __wt_start=$(date -u +%%Y-%%m-%%dT%%H:%%M:%%S.000Z); __wt_cmd=$(HISTTIMEFORMAT= history 1 | sed 's/^ *[0-9]* *//'); }; }
__wt_prompt() { local rc=$?; [ -n "$__wt_start" ] && [ -n "$__wt_cmd" ] && %(py)s %(wt)s _log "$__wt_start" "$rc" "$PWD" "$__wt_cmd"; __wt_start=""; __wt_cmd=""; }
trap '__wt_debug' DEBUG
PROMPT_COMMAND=__wt_prompt
PS1='[walkthrough] \w $ '
'''


def cmd_shell(out: Path) -> int:
    """The human form: an interactive bash whose every command line lands in
    transcript.jsonl (from the prompt hook) and whose screen lands in
    typescript.txt (from script(1))."""
    rc_file = out / "shell.rc"
    rc_file.write_text(SHELL_RC % {"out": shlex.quote(str(out)), "py": shlex.quote(sys.executable),
                                   "wt": shlex.quote(str(Path(__file__).resolve()))})
    cwd = (out / "cwd").read_text().strip() if (out / "cwd").exists() else os.getcwd()
    argv = script_argv(out / "typescript.txt", rc_file)
    return subprocess.call(argv, cwd=cwd, env=scrubbed_env({"WT_OUT": str(out)}))


def script_is_util_linux() -> bool:
    """True when script(1) is util-linux's (Linux), whose `--version` names it.
    BSD script (macOS) has no `--version` and prints a usage error instead."""
    try:
        p = subprocess.run(["script", "--version"], capture_output=True, text=True,
                           stdin=subprocess.DEVNULL, timeout=10)
    except (OSError, subprocess.SubprocessError):
        return False
    return "util-linux" in (p.stdout + p.stderr)


def script_argv(typescript: Path, rc_file: Path) -> list:
    """script(1) argv for the recorded shell (finding 295): util-linux takes the
    command as one `-c` string and rejects trailing arguments; BSD takes the
    command as trailing arguments."""
    inner = ["bash", "--rcfile", str(rc_file), "-i"]
    if script_is_util_linux():
        return ["script", "-q", "-a", str(typescript), "-c", shlex.join(inner)]
    return ["script", "-q", "-a", str(typescript), *inner]


def cmd_log(out: Path, start: str, rc: str, cwd: str, command: str) -> None:
    append_jsonl(out / "transcript.jsonl", {
        "at": start, "end": now_iso(), "source": "terminal", "cwd": cwd, "cmd": command,
        "rc": int(rc) if rc.lstrip("-").isdigit() else rc, "out": None})


def cmd_import_agent(out: Path, jsonl: Path) -> int:
    """Tool calls the persona made outside its terminal (its own Read, Bash
    not through `wt run`, WebFetch) are commands the walker ran; they go into
    the transcript with source agent-tool. Uses the stranger kit's reader."""
    sys.path.insert(0, str(KIT.parent / "stranger_kit"))
    import stranger  # noqa: E402
    steps = stranger.timeline(stranger.events(jsonl))
    results = {s["id"]: s for s in steps if s["kind"] == "result"}
    n = 0
    for s in steps:
        if s["kind"] != "call":
            continue
        raw = s["command"]
        if raw.startswith("<"):
            name, _, js = raw[1:].partition("> ")
            try:
                inp = json.loads(js)
            except json.JSONDecodeError:
                inp = {}
            arg = inp.get("file_path") or inp.get("url") or inp.get("pattern") or inp.get("query") or ""
            command, tool = f"{name} {arg}".strip(), name
        else:
            tool = "Bash"
            command = raw
            segs = segments(command)
            if segs and all(seg[0] in ("wt", "wt.py") for seg in segs):
                continue
        r = results.get(s["id"], {})
        append_jsonl(out / "transcript.jsonl", {
            "at": s.get("at") or "", "end": r.get("at"), "source": "agent-tool", "tool": tool,
            "cmd": command,
            "rc": "error" if r.get("is_error") else None, "out": (r.get("text") or "")[:OUTPUT_KEEP]})
        n += 1
    return n


def auto_break(out: Path, item: str) -> None:
    """Persona form of S3: when session.json says `"breaks": "auto"` and the
    checklist item after `item` is marked with BREAK_MARK, apply the next
    break and verify it, printing nothing (the result is in breaks.json)."""
    s = session(out)
    if s.get("breaks") != "auto":
        return
    items = parse_checklist(Path(s["script"]))["items"]
    ids = [it["id"] for it in items]
    if item not in ids or ids.index(item) + 1 >= len(ids):
        return
    if BREAK_MARK not in items[ids.index(item) + 1]["text"]:
        return
    br = [sys.executable, str(KIT / "breaks.py")]
    extra = ["--writ", s["writ"]] if s.get("writ") else []
    env = dict(os.environ, WT_OUT=str(out))
    subprocess.run(br + ["next", "--out", str(out)] + extra, env=env, stdin=subprocess.DEVNULL,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    subprocess.run(br + ["verify", "--last", "--out", str(out)] + extra, env=env, stdin=subprocess.DEVNULL,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def reveal(out: Path) -> str:
    """What the facilitator says at the end of S3: each break's truth."""
    p = out / "breaks.json"
    if not p.exists():
        return "no breaks were applied in this session\n"
    sys.path.insert(0, str(KIT))
    import breaks  # noqa: E402
    rec = json.loads(p.read_text())
    return "".join(f"break {b['n']}: {breaks.describe(b)}\n" for b in rec.get("breaks", []))


# ---------------------------------------------------------------------------
# Scorer (reads OUT only)
# ---------------------------------------------------------------------------

def read_notes(out: Path) -> list[dict]:
    notes = []
    for i, line in enumerate((out / "notes.md").read_text().splitlines(), 1):
        m = NOTE_LINE.match(line)
        if m:
            notes.append({"line": i, "at": m.group(1), "t": parse_iso(m.group(1)),
                          "kind": m.group(2), "text": m.group(3)})
    return notes


def read_transcript(out: Path) -> list[dict]:
    recs = []
    p = out / "transcript.jsonl"
    for i, line in enumerate(p.read_text().splitlines() if p.exists() else [], 1):
        try:
            r = json.loads(line)
        except json.JSONDecodeError:
            continue
        r["line"] = i
        r["t"] = parse_iso(r["at"]) if r.get("at") else None
        recs.append(r)
    return sorted(recs, key=lambda r: (r["t"] is None, r["t"] or 0))


def first_line(text: str | None) -> str:
    return next((l.strip() for l in (text or "").splitlines() if l.strip()), "")


# Measure 6 (S3 only): a diagnosis matches the truth when it names what the
# break left behind and says what happened to it, in the walker's words.
# Each rule is (terms of which one must appear, from the break's state or
# fixed) and is read case blind. CC confirms each yes or no by hand.
DIAGNOSIS_RULES = {
    "refusal": [("file",), ("refus", "reject", "not seal", "n't seal", "did not seal",
                            "drop", "overwr", "clobber", "removed", "lost", "deleted",
                            "other agent", "another agent", "second agent", "stale")],
    "killed-hook": [("hook",), ("kill", "crash", "died", "interrupt", "did not finish",
                                "didn't finish", "never finish", "stopped", "never sealed",
                                "not sealed", "aborted")],
    "stale-claim": [("spec", "claim"), ("exited", "gone", "dead", "stale", "abandon",
                                         "no longer", "ended", "not running", "orphan")],
}


def diagnosis_terms(entry: dict) -> list[tuple]:
    st = entry.get("state", {})
    groups = []
    for g in DIAGNOSIS_RULES.get(entry.get("break"), []):
        terms = []
        for t in g:
            if t == "file":
                terms += [st["file"]] if st.get("file") else []
            elif t == "spec" and st.get("spec"):
                terms.append(st["spec"])
            else:
                terms.append(t)
        groups.append(tuple(terms))
    return groups


def diagnoses(out: Path, notes: list[dict]) -> list[dict] | None:
    """Per break in OUT/breaks.json: the walker's `wt diagnosis` notes written
    after it was applied and before the next one, and whether they match."""
    p = out / "breaks.json"
    if not p.exists():
        return None
    try:
        entries = json.loads(p.read_text()).get("breaks", [])
    except json.JSONDecodeError:
        return None
    starts = [parse_iso(e["done_at"]) for e in entries]
    res = []
    for i, e in enumerate(entries):
        lo, hi = starts[i], starts[i + 1] if i + 1 < len(starts) else float("inf")
        said = [n for n in notes if n["kind"] == "diagnosis" and lo <= n["t"] < hi]
        text = " ".join(n["text"] for n in said).lower()
        groups = diagnosis_terms(e)
        hits = [[t for t in g if t.lower() in text] for g in groups]
        matched = bool(said) and all(hits)
        res.append({"n": e["n"], "break": e["break"], "expected_check": e.get("expected_check"),
                    "diagnosis": [n["text"] for n in said],
                    "refs": [f"notes.md line {n['line']}" for n in said],
                    "matched": "yes" if matched else "no", "terms_hit": hits,
                    "why": None if said else "no diagnosis note after this break"})
    return res


def score(out: Path, first_number: int | None = None, evidence: str | None = None) -> dict:
    s = session(out)
    cl = parse_checklist(Path(s["script"]))
    notes, recs = read_notes(out), read_transcript(out)
    ev = evidence or str(out)
    walker = s.get("walker", "walker")
    cmds = []
    for r in recs:
        segs = (segments(r["cmd"]) if r.get("tool", "Bash") == "Bash"
                else [r["cmd"].split(" ", 1)])
        segs = [seg for seg in segs if seg and seg[0]]
        if segs and all(is_kit(seg) for seg in segs):
            continue
        cmds.append((r, segs))

    steps = {n["text"].split()[0]: n for n in notes if n["kind"] == "step" and n["text"].split()}
    missing = [it["id"] for it in cl["items"] if it["id"] not in steps]
    last = cl["items"][-1]["id"] if cl["items"] else None
    t0 = next((r["t"] for r, _ in cmds if r["t"] is not None), None)
    minutes = (round((steps[last]["t"] - t0) / 60, 1)
               if last in steps and t0 is not None else None)

    stuck = [{"why": "note", "at": n["at"], "text": n["text"], "ref": f"notes.md line {n['line']}"}
             for n in notes if n["kind"] == "stuck"]
    off = []
    for r, segs in cmds:
        ref = f"transcript.jsonl line {r['line']}"
        for seg in segs:
            if is_kit(seg):
                continue
            text = " ".join(seg)
            if is_help(seg):
                stuck.append({"why": "help", "at": r["at"], "text": text, "ref": ref})
            for d in doc_reads(seg):
                if not doc_named(d, cl["docs"]):
                    stuck.append({"why": "doc not named", "at": r["at"], "text": text, "ref": ref})
            if not any(matches(seg, p) for p in cl["commands"]):
                off.append({"at": r["at"], "cmd": text, "source": r["source"], "ref": ref})
    stuck.sort(key=lambda x: x["at"])

    receipts = [n for n in notes if n["kind"] == "receipt"]
    receipt = receipts[-1]["text"] if receipts else None

    findings, num = [], first_number
    for n in notes:
        if n["kind"] != "surprise" or NONE_SURPRISE.match(n["text"]):
            continue
        expect = next((e for e in reversed(notes) if e["kind"] == "expect" and e["t"] <= n["t"]), None)
        cmd = next((r for r, _ in reversed(cmds) if r["t"] is not None and r["t"] <= n["t"]), None)
        done = [st for st in notes if st["kind"] == "step" and st["t"] <= n["t"]]
        done_ids = {d["text"].split()[0] for d in done if d["text"].split()}
        item = next((it["id"] for it in cl["items"] if it["id"] not in done_ids), last)
        findings.append({
            "number": num, "item": item, "surprise": n["text"],
            "expected": expect["text"] if expect else None,
            "cmd": cmd["cmd"] if cmd else None, "rc": cmd.get("rc") if cmd else None,
            "said": first_line(cmd.get("out")) if cmd else None,
            "refs": [f"notes.md line {n['line']}"] + ([f"transcript.jsonl line {cmd['line']}"] if cmd else [])})
        if num is not None:
            num += 1

    return {"script": cl["id"], "title": cl["title"], "walker": walker, "evidence": ev,
            "complete": not missing, "missing_items": missing, "minutes": minutes,
            "stuck": stuck, "off_script": off,
            "receipt_sentence": receipt, "receipt_score": "for CC: right, partly right, wrong, or could not say",
            "findings": findings, "next_free_number": num,
            "diagnosis": diagnoses(out, notes) if cl["id"] == "S3" else None}


def render(sc: dict) -> str:
    L = [f"# {sc['script']} walkthrough, {sc['walker']}", ""]
    L.append(f"1. Minutes, first command to {sc['script']}'s last item: "
             + (f"{sc['minutes']}" if sc["minutes"] is not None else "not complete")
             + ("" if sc["complete"] else f" (items with no step line: {', '.join(sc['missing_items'])})"))
    L.append(f"2. Did not know what to do next: {len(sc['stuck'])}")
    for x in sc["stuck"]:
        L.append(f"   - {x['at']} {x['why']}: {x['text']} ({x['ref']})")
    L.append(f"3. Commands not in the script: {len(sc['off_script'])}")
    for x in sc["off_script"]:
        L.append(f"   - {x['at']} `{x['cmd']}` ({x['source']}, {x['ref']})")
    L.append("4. Receipt sentence: " + (f"\"{sc['receipt_sentence']}\"" if sc["receipt_sentence"]
                                        else "could not say (no receipt note)")
             + f" [{sc['receipt_score']}]")
    L.append(f"5. Findings: {len(sc['findings'])}")
    for f in sc["findings"]:
        num = f["number"] if f["number"] is not None else "NNN"
        L.append(f"- **{num} ({sc['walker']}, {sc['script']} {f['item']}; `{sc['evidence']}`, "
                 f"{', '.join(f['refs'])}): {f['surprise']}** Expected: "
                 f"\"{f['expected'] or '(no expect line)'}\". Ran `{f['cmd'] or '(none)'}`"
                 f" (rc {f['rc']}); first line of output: \"{f['said'] or ''}\".")
    if sc.get("diagnosis") is not None:
        d = sc["diagnosis"]
        L.append(f"6. Diagnosis matched truth (breaks.json): "
                 f"{sum(x['matched'] == 'yes' for x in d)} of {len(d)} [for CC to confirm]")
        for x in d:
            said = " / ".join(f"\"{t}\"" for t in x["diagnosis"]) or x["why"]
            L.append(f"   - break {x['n']} {x['break']}: {x['matched']}; {said}"
                     + (f" ({', '.join(x['refs'])})" if x["refs"] else ""))
    elif sc["script"] == "S3":
        L.append("6. Diagnosis matched truth: no breaks.json in this run")
    if sc["next_free_number"] is not None:
        L.append(f"Next free number: {sc['next_free_number']}.")
    return "\n".join(L) + "\n"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("start"); s.add_argument("out", type=Path)
    s.add_argument("--script", required=True); s.add_argument("--repo", type=Path, required=True)
    s.add_argument("--walker", default="walker")
    r = sub.add_parser("run"); r.add_argument("command", nargs="+")
    r.add_argument("--timeout", type=int, default=None)
    sub.add_parser("shell")
    a = sub.add_parser("agent"); a.add_argument("task", nargs="+")
    a.add_argument("--timeout", type=int, default=540)
    for k in NOTE_KINDS:
        n = sub.add_parser(k); n.add_argument("text", nargs="+")
    lg = sub.add_parser("_log")
    for k in ("start", "rc", "cwd", "command"):
        lg.add_argument(k)
    sub.add_parser("reveal")
    im = sub.add_parser("import-agent"); im.add_argument("jsonl", type=Path)
    sc = sub.add_parser("score"); sc.add_argument("out", type=Path)
    sc.add_argument("--first-number", type=int); sc.add_argument("--evidence")
    args = ap.parse_args()
    if args.cmd == "start":
        cmd_start(args.out, args.script, args.repo, args.walker)
    elif args.cmd == "run":
        sys.exit(cmd_run(out_dir(), " ".join(args.command), args.timeout))
    elif args.cmd == "shell":
        sys.exit(cmd_shell(out_dir()))
    elif args.cmd == "agent":
        sys.exit(cmd_agent(out_dir(), " ".join(args.task), args.timeout))
    elif args.cmd in NOTE_KINDS:
        out = out_dir()
        print(add_note(out, args.cmd, " ".join(args.text)))
        if args.cmd == "step":
            auto_break(out, " ".join(args.text).split()[0])
    elif args.cmd == "reveal":
        print(reveal(out_dir()), end="")
    elif args.cmd == "_log":
        cmd_log(out_dir(), args.start, args.rc, args.cwd, args.command)
    elif args.cmd == "import-agent":
        print(f"imported {cmd_import_agent(out_dir(), args.jsonl)} tool call(s)")
    else:
        result = score(args.out, args.first_number, args.evidence)
        text = render(result)
        (args.out / "score.json").write_text(json.dumps(result, indent=2))
        (args.out / "score.md").write_text(text)
        print(text, end="")


if __name__ == "__main__":
    main()
