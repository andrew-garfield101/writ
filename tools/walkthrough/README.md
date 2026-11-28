# Walkthrough kit

A walkthrough is a usability test of writ with a person, or a persona agent standing in for one, as the harness. The walker follows one script, says what they expect before each command and what surprised them after, and the kit records it. The scorer then reads the recorded files and prints five results per script.

The scripts are in `checklists/`, one checklist per file:

- `S1.md` Install, `writ init -y`, read what it wrote, run one agent, read the receipt, `git log`.
- `S2.md` Two agents on one repository, one `writ finish`, read the survival line and the shared files line.
- `S3.md` Something goes wrong on purpose. Can the walker find out what happened from `writ doctor` alone?
- `S4.md` Upgrade from 0.4.5 to 0.4.6 on a repository with history.
- `S5.md` Uninstall and leave the repository as it was.

Each walkthrough runs in a scratch copy of a repository, never in a checkout you care about.

## Record a walkthrough (a person)

```bash
KIT=/path/to/writ/tools/walkthrough
python3 $KIT/wt.py start /tmp/wt/S1-me-1 --script S1 --repo /tmp/wt/repo --walker me
export WT_OUT=/tmp/wt/S1-me-1
alias wt="python3 $KIT/wt.py"
wt shell
```

`wt shell` opens a recorded shell in the repository. Every command line lands in `transcript.jsonl` with its start time and exit code, and the screen lands in `typescript.txt`. Inside it, write your notes:

```bash
wt expect "init will add a hidden folder and nothing else"
writ init -y
wt surprise "it also changed CLAUDE.md"
wt stuck "not sure how to see what the agent did"
wt step S1.3
wt receipt "one sentence on what the receipt proves"
```

Each note is one timestamped line in `notes.md`. Write `wt surprise none` when nothing surprised you. A run is complete when every checklist item has a `wt step` line.

## Record a walkthrough (a persona agent)

```bash
python3 $KIT/persona.py setup RUN --script S1
python3 $KIT/persona.py launch RUN
python3 $KIT/persona.py collect RUN --evidence EVIDENCE_DIR --first-number N
```

`setup` builds a small Python web API with three commits and no writ, copies the public README and book pages at a release tag into `RUN/writ-docs/`, and puts a `wt` command and exactly one writ on the persona's PATH. `launch` starts one Claude Code session in headless mode that plays an engineer who uses git daily and has never heard of writ. Its terminal is `wt run '<command>'`, which records each command and its output and runs it without the Claude Code session variables, so writ sees a person's environment. Its coding agent is `wt agent '<task>'`, a second headless Claude Code session in the repository. `collect` adds any tool calls the persona made outside its terminal, copies writ's own records, audits the commits writ made, and scores.

## Score

```bash
python3 $KIT/wt.py score OUT --first-number N
```

The scorer reads `session.json`, `notes.md`, `transcript.jsonl` and the script's checklist, nothing else, and writes `score.md` and `score.json`:

1. Minutes from the first command to the `wt step` line of the script's last item.
2. Count of moments the walker did not know what to do next: each `wt stuck` note, each `--help`, `-h`, `writ help` or bare `writ`, and each read of a `.md` page the script does not name.
3. Commands run that the script does not list, each one listed. Kit commands are left out, except `wt agent`.
4. The walker's receipt sentence, verbatim, for the team to score as right, partly right, wrong, or could not say.
5. Findings: each surprise note other than `none`, with the expect note before it, the command it followed, and the first line of that command's output.

## Tests

```bash
python3 -m pytest tools/walkthrough -q
```

Python 3.11 or later.
