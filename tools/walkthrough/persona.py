#!/usr/bin/env python3
"""Persona form of a walkthrough: one fresh Claude Code session plays a
person meeting writ for the first time and walks one script with the kit.

    persona.py setup RUN --script S1 [--writ BIN] [--docs-ref v0.4.6]
    persona.py launch RUN [--timeout SECS]
    persona.py collect RUN [--evidence DIR] [--first-number N]

setup builds RUN/repo (a small Python web API with three commits and no
writ), RUN/writ-docs (the public README and book pages at --docs-ref, as a
person would read them on the project page), RUN/<script>.md, RUN/.bin/wt
and RUN/out (the recorder's files). launch starts the persona with
`claude -p --dangerously-skip-permissions` (as bench/fleet/live_fleet.sh
does) in RUN, with a PATH holding exactly one writ. collect imports the
persona's own tool calls, copies writ's records from the repo, audits the
commits made since setup with the stranger kit's finish_audit.py, scores,
and copies everything to --evidence.
"""
from __future__ import annotations

import argparse
import json
import shlex
import shutil
import subprocess
import sys
import time
from pathlib import Path

KIT = Path(__file__).resolve().parent
REPO_ROOT = KIT.parent.parent
sys.path.insert(0, str(KIT))
sys.path.insert(0, str(KIT.parent / "stranger_kit"))
import stranger  # noqa: E402
import wt  # noqa: E402

DOC_PATHS = ("README.md", "book/src/getting-started/quickstart.md",
             "book/src/getting-started/installation.md",
             "book/src/getting-started/your-first-convergence.md",
             "book/src/guides/multi-agent-workflow.md", "book/src/troubleshooting.md",
             "CHANGELOG.md")
FIXTURE = "fixture@example.invalid"

PROMPT = """You are taking part in a usability study, playing a person. Stay in the role the whole time.

Who you are: a software engineer who uses git every day. You have never heard of a tool called writ. A teammate suggested you try it on one of your repositories, and you have about half an hour.

Your repository: {repo} (a small Python web API).
The tool's public docs, as you would find them on its project page: {docs} (README.md, and book pages under getting-started/, guides/ and troubleshooting.md). Read them the way you would on the web.
Your checklist: {checklist}. Follow it item by item, in order.

How you work in this study:
- Your terminal is `wt run '<command>'`. Run every shell command through it, including reading files (`wt run 'cat <file>'`). It starts in your repository and keeps your current directory between commands, like a real terminal. Do not read, search or edit files any other way.
- When the checklist asks you to give a coding agent a task, run `wt agent '<task>'`. It starts a coding agent in your current directory with your task, waits for it to finish, and prints its final answer. It can take several minutes, so give that shell call a timeout of 600000 ms.
- Think aloud in notes, in your own words, short and honest:
  - before every command: `wt expect '<one line: what you expect it to do or print>'`
  - after every command: `wt surprise '<one line: what surprised you, or none>'`
  - whenever you stop because you do not know what to do next, or you go looking for help: `wt stuck '<one line>'`
  - when a checklist item is done: `wt step {sid}.<n>`
  - for the receipt item: `wt receipt '<one sentence>'`
  You may put a note and a command in one shell call, for example `wt expect '...' && wt run '...'`, but write the surprise note after you have read the output.
- Use only the docs folder and what the tools print. Do not look at the tool's source code or search the web.
- If something goes wrong, do what a user would: try what the docs or the tool's output suggest, or give up on that item and say so in a note. Nobody will answer questions; do not wait for one.

When the last checklist item is done, end with one short paragraph: would you keep using this tool on this repository, and why.
"""
# Lines a script adds to the prompt's list of notes (S1's prompt is unchanged).
PROMPT_EXTRA = {
    "S3": "- after each break, before any fix: `wt diagnosis '<what happened and what you would do>'`\n"
          "- for the last item: `wt reveal` prints what the breaks were\n",
}


def run(args: list, cwd: Path, **kw) -> subprocess.CompletedProcess:
    return subprocess.run(args, cwd=cwd, capture_output=True, text=True, check=True, **kw)


# The roundtrip kit's "python-api" scaffold (TEAM_WRIT_DOCS/testing/roundtrip/scaffolds.py),
# vendored byte for byte so the kit and the release checks that use it (breaks.py prepare,
# bench/release_checks/doctor_seal_refused.sh) run from any checkout, CI included, not only
# from one that sits beside TEAM_WRIT_DOCS.
PYTHON_API_SCAFFOLD = {
    "app.py": (
        "from flask import Flask\n\n"
        "app = Flask(__name__)\n\n"
        "@app.route(\"/\")\n"
        "def index():\n"
        "    return {\"status\": \"ok\"}\n\n"
        "if __name__ == \"__main__\":\n"
        "    app.run(debug=True)\n"
    ),
    "models.py": (
        "class User:\n"
        "    def __init__(self, name: str, email: str):\n"
        "        self.name = name\n"
        "        self.email = email\n"
    ),
    "requirements.txt": "flask>=3.0\npytest>=8.0\n",
    "README.md": "# API Project\n\nA simple Flask API.\n",
    ".gitignore": "__pycache__/\n*.pyc\n.env\nvenv/\n",
}


def python_api_scaffold(repo: Path) -> None:
    """Write the python-api scaffold's five files into repo."""
    for rel, text in PYTHON_API_SCAFFOLD.items():
        (repo / rel).write_text(text)


def build_repo(repo: Path) -> None:
    """A small Python web API with three commits: the roundtrip python-api
    scaffold, then a health route, then a test for it."""
    repo.mkdir(parents=True)
    run(["git", "init", "-q", "-b", "main"], repo)
    run(["git", "config", "user.email", FIXTURE], repo)
    run(["git", "config", "user.name", "fixture"], repo)
    python_api_scaffold(repo)
    run(["git", "add", "-A"], repo)
    run(["git", "commit", "-qm", "initial api"], repo)
    (repo / "README.md").write_text(
        "# notes api\n\nA small Flask API for notes.\n\n"
        "    pip install -r requirements.txt\n    python -m pytest\n")
    run(["git", "add", "-A"], repo)
    run(["git", "commit", "-qm", "readme"], repo)
    (repo / ".gitignore").write_text("__pycache__/\n*.pyc\n.venv/\n")
    run(["git", "add", "-A"], repo)
    run(["git", "commit", "-qm", "ignore python caches"], repo)


def cmd_setup(run_dir: Path, script: str, writ_bin: str, docs_ref: str,
              prepare_real: bool = True) -> None:
    if run_dir.exists() and any(run_dir.iterdir()):
        sys.exit(f"{run_dir} is not empty; use a fresh RUN")
    run_dir.mkdir(parents=True, exist_ok=True)
    repo, docs, out, bindir = run_dir / "repo", run_dir / "writ-docs", run_dir / "out", run_dir / ".bin"
    build_repo(repo)
    for p in DOC_PATHS:
        r = subprocess.run(["git", "show", f"{docs_ref}:{p}"], cwd=REPO_ROOT, capture_output=True, text=True)
        if r.returncode == 0:
            dest = docs / p.removeprefix("book/src/")
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(r.stdout)
    shutil.copy(wt.checklist_for(script), run_dir / f"{script}.md")
    bindir.mkdir()
    shim = bindir / "wt"
    shim.write_text(f"#!/bin/sh\nexec {shlex.quote(sys.executable)} {shlex.quote(str(KIT / 'wt.py'))} \"$@\"\n")
    shim.chmod(0o755)
    wt.cmd_start(out, str(run_dir / f"{script}.md"), repo, "persona-1")
    w = Path(shutil.which(writ_bin) or writ_bin).resolve()
    path = f"{bindir}:" + stranger.path_with_one_writ(w, wt.scrubbed_env()["PATH"], run_dir / ".path-mirror")
    seen = shutil.which("writ", path=path)
    if not seen or Path(seen).resolve() != w:
        sys.exit(f"PATH resolves writ to {seen!r}, not {w}")
    prepared = None
    if script == "S3":
        # S3 starts from writ initialized and one agent task finished, not
        # committed; `wt step` applies the breaks (breaks.py, "breaks": "auto").
        import breaks  # noqa: E402
        prepared = breaks.prepare(repo, str(w), real_agent=prepare_real, path=path)
        sj = json.loads((out / "session.json").read_text())
        sj.update(breaks="auto", writ=str(w))
        (out / "session.json").write_text(json.dumps(sj, indent=2))
    meta = {"script": script, "writ": str(w),
            "writ_version": run([str(w), "--version"], run_dir).stdout.strip(),
            "claude_version": run(["claude", "--version"], run_dir).stdout.strip(),
            "docs_ref": docs_ref, "docs_commit": run(["git", "rev-parse", docs_ref + "^{commit}"], REPO_ROOT).stdout.strip(),
            "head_at_setup": run(["git", "rev-parse", "HEAD"], repo).stdout.strip(),
            "path": path, "setup_at": wt.now_iso(), "prepared": prepared}
    meta["prompt"] = PROMPT.format(repo=repo, docs=docs, checklist=run_dir / f"{script}.md", sid=script)
    if script in PROMPT_EXTRA:
        anchor = "  You may put a note"
        meta["prompt"] = meta["prompt"].replace(anchor, PROMPT_EXTRA[script].replace("- ", "  - ") + anchor, 1)
    (run_dir / "persona.json").write_text(json.dumps(meta, indent=2))
    print(f"setup: {run_dir} ({meta['writ_version']}, {meta['claude_version']})")


def cmd_launch(run_dir: Path, timeout: int) -> None:
    meta = json.loads((run_dir / "persona.json").read_text())
    out = run_dir / "out"
    env = wt.scrubbed_env({"PATH": meta["path"], "WT_OUT": str(out)})
    meta["launched_at"] = wt.now_iso()
    t0 = time.monotonic()
    with open(out / "persona.jsonl", "w") as so, open(out / "persona.stderr", "w") as se:
        try:
            p = subprocess.run(["claude", "-p", meta["prompt"], "--dangerously-skip-permissions",
                                "--output-format", "stream-json", "--verbose"],
                               cwd=run_dir, env=env, stdout=so, stderr=se,
                               stdin=subprocess.DEVNULL, timeout=timeout)
            meta["persona_rc"] = p.returncode
        except subprocess.TimeoutExpired:
            meta["persona_rc"] = "timeout"
    meta["ended_at"] = wt.now_iso()
    meta["persona_seconds"] = round(time.monotonic() - t0)
    (run_dir / "persona.json").write_text(json.dumps(meta, indent=2))
    print(f"persona exited rc {meta['persona_rc']} after {meta['persona_seconds']} s")


def cmd_collect(run_dir: Path, evidence: Path | None, first_number: int | None) -> None:
    meta = json.loads((run_dir / "persona.json").read_text())
    out, repo = run_dir / "out", run_dir / "repo"
    if not any(json.loads(l).get("source") == "agent-tool"
               for l in (out / "transcript.jsonl").read_text().splitlines() if l.strip()):
        meta["imported_tool_calls"] = wt.cmd_import_agent(out, out / "persona.jsonl")
    rec = out / "writ-records"
    rec.mkdir(exist_ok=True)
    for src in (".writ/hooks.log", ".writ/security/events.jsonl"):
        if (repo / src).exists():
            shutil.copy(repo / src, rec / Path(src).name)
    if (repo / ".writ" / "specs").exists():
        specs = {f.stem: json.loads(f.read_text()) for f in (repo / ".writ" / "specs").glob("*.json")}
        (rec / "specs.json").write_text(json.dumps(specs, indent=2))
    lg = subprocess.run([meta["writ"], "log", "--all", "--format", "json"], cwd=repo,
                        capture_output=True, text=True, env=wt.scrubbed_env())
    (rec / "seals.json").write_text(lg.stdout or "[]")
    commits = subprocess.run(["git", "rev-list", "--reverse", f"{meta['head_at_setup']}..HEAD"],
                             cwd=repo, capture_output=True, text=True).stdout.split()
    meta["commits_since_setup"] = commits
    if commits:
        (out / "receipt.txt").write_text(subprocess.run(
            ["git", "log", "--format=%H%n%B", f"{meta['head_at_setup']}..HEAD"],
            cwd=repo, capture_output=True, text=True).stdout)
        a = subprocess.run(["python3", str(KIT.parent / "stranger_kit" / "finish_audit.py"), *commits],
                           cwd=repo, capture_output=True, text=True,
                           env=dict(wt.scrubbed_env(), WRIT_AUDIT_REPO=str(repo)))
        (rec / "audit.txt").write_text(a.stdout + a.stderr)
        meta["audit_rc"] = a.returncode
    (rec / "git-log.txt").write_text(subprocess.run(
        ["git", "log", "--stat", "--format=fuller"], cwd=repo, capture_output=True, text=True).stdout)
    (rec / "git-status.txt").write_text(subprocess.run(
        ["git", "status", "--porcelain", "--ignored"], cwd=repo, capture_output=True, text=True).stdout)
    (run_dir / "persona.json").write_text(json.dumps(meta, indent=2))
    ev = str(evidence) if evidence else str(out)
    sc = wt.score(out, first_number, ev)
    text = wt.render(sc)
    (out / "score.json").write_text(json.dumps(sc, indent=2))
    (out / "score.md").write_text(text)
    print(text, end="")
    if evidence:
        evidence.mkdir(parents=True, exist_ok=True)
        shutil.copytree(out, evidence, dirs_exist_ok=True)
        shutil.copy(run_dir / "persona.json", evidence / "persona.json")
        shutil.copy(run_dir / f"{meta['script']}.md", evidence / f"{meta['script']}.md")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("setup"); s.add_argument("run", type=Path)
    s.add_argument("--script", default="S1"); s.add_argument("--writ", default="/opt/homebrew/bin/writ")
    s.add_argument("--docs-ref", default="v0.4.6")
    s.add_argument("--simulated-agent", action="store_true",
                   help="S3: prepare the finished task through writ's hooks, not a real agent")
    l = sub.add_parser("launch"); l.add_argument("run", type=Path)
    l.add_argument("--timeout", type=int, default=3600)
    c = sub.add_parser("collect"); c.add_argument("run", type=Path)
    c.add_argument("--evidence", type=Path); c.add_argument("--first-number", type=int)
    a = ap.parse_args()
    if a.cmd == "setup":
        cmd_setup(a.run, a.script, a.writ, a.docs_ref, not a.simulated_agent)
    elif a.cmd == "launch":
        cmd_launch(a.run, a.timeout)
    else:
        cmd_collect(a.run, a.evidence, a.first_number)


if __name__ == "__main__":
    main()
