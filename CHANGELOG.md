# Changelog

All notable changes to writ will be documented in this file.

Format based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
This project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.4.8] — 2026-12-31

### Added

- A git worktree is a writ checkout with no second `writ init`. Every writ command, and the auto seal hook, finds the store the same way: `WRIT_DIR` when set, otherwise the first directory up from where it runs that holds `.writ/` or `.git`; when that is a linked worktree (its `.git` is a file), git's common directory leads to the main checkout, whose `.writ/` is the store. So `writ status`, `seal`, `doctor`, `log` and `show` work inside a worktree (a sibling `git worktree add ../x`, or Claude Code's `.claude/worktrees/<name>`) and from any subdirectory, with paths relative to that checkout; a path you type is taken relative to the directory you typed it in. Each worktree keeps its own state in the main store under `.writ/workspaces/wt-<git worktree id>/`, created the first time writ runs there, and nothing is written inside the worktree. A seal made in a worktree records the worktree, its branch and its git HEAD commit in a new signed `origin` field; seals without it hash and verify exactly as before. `writ log --all` in the main checkout lists the seals made in its worktrees. `writ init` inside a worktree exits 1, writes nothing and names the main checkout's store (or, when main has none, says to run `writ init` there); a new `.writignore` lists `.claude/worktrees/`, and a worktree's `.git` file is never counted as a change. The main checkout still never counts a nested worktree's files as its own. (findings 267, 268)
- `writ finish` in the main checkout folds the work of every git worktree onto main. For each worktree whose specs are done, it merges the paths those specs sealed with the existing three way engine, from the commit where the worktree's last seal forked from main, so a worktree made from an old commit never undoes main's later work, and files the worktree never sealed come out as main has them. Each fold records one converge seal with no spec, signed, that names the worktree, its branch, the base commit and both seals it joined. A worktree that cannot be folded cleanly (the same lines changed in both, unsealed changes there, a spec there still claimed by a running agent, or a path that is no longer a worktree of this repository) is skipped whole with one line saying why, for example "worktree wt-x (../wt-x) not converged: changed in main (seal 3f2a…) and in wt-x (seal 9c41…): a.txt line 12; in ../wt-x, take main's a.txt line 12 into your copy and seal it, then finish again". Finish commits the rest, records the skip in main's store, and exits 1 so scripts notice; `writ finish --dry-run` prints the same lines and exits 1 too. A worktree removed before finish is folded from what it sealed, with the line "worktree wt-x (../wt-x): its path is gone; committed what it sealed (a.txt); anything it left unsealed is lost with it". Survival checks a worktree's open specs against that worktree's files, judges committed work against main's HEAD from any checkout, and never counts a converge seal as evidence that a line was meant to go, so a fold that drops a sealed line reads red.
- After a `writ finish` that skipped a git worktree, `writ doctor` reports it as a `worktree_unconverged` finding carrying the skip line, which says what clears it, and its next action is that line rather than another finish that would skip the worktree again; the done specs waiting in a skipped worktree are no longer counted as waiting for `writ finish`. A worktree skipped because a spec there is still claimed by a running agent is an info line instead, since it clears when the agent stops. The finding goes when a finish folds the worktree, when the worktree is removed, or when none of its specs is done and uncommitted.
- `writ show` and `writ log --all` print where a seal made in a git worktree came from ("made in: worktree wt-x (branch wt-x) at commit 3f2a…") and what a converge seal joined ("converged: worktree wt-x (branch wt-x), base 9c41…, from seal 5d02… into main seal 3dfd…").
- `writ finish` folds worktrees in a fixed order: the one whose sealed paths overlap least with what is already folded first, then the one with more seals, then by name. Worktrees that changed different lines of the same file fold to the same result in any order; when two changed the same lines, this order decides which one is skipped, the same way whatever the worktrees are called.
- `writ finish` tells whether an agent is still working in a git worktree from the auto seal hook's own records: a hook that runs in a linked worktree now writes that worktree's top as `root` on its start record in `.writ/hooks.log` (main checkout records are unchanged), and a worktree where an agent's newest record has no Stop, SubagentStop or SessionEnd after it, within 30 minutes, is skipped as live with one line naming the agent, for example "worktree wt-x (../wt-x) is live: agent Explore (a1b2c3…) is still running; finish again after it stops". When the hook has recorded nothing there, a spec claimed by a running process decides, as before. Doctor shows it as an info line.
- `writ finish` resolves one kind of conflict when it folds a git worktree: main and the worktree both inserted different lines at the same point. It keeps both, the lines of the older seal first, records the resolution in the converge seal's signed `converged_from`, and prints it under the worktree's line and in the commit body, for example "a.txt after line 5: both kept, main's lines first (main seal 3f2a…, wt-x seal 9c41…)". Any other conflict, including import blocks and two different changes to the same line, still skips the worktree. `[worktree] resolve = false` in `.writ/config.toml` turns it off.
- A git worktree removed together with its branch, as Claude Code does, is still folded from what it sealed; until then `writ doctor` shows an info line naming its waiting specs, for example "worktree wt-x (../wt-x) is gone; its sealed work (s1) folds from the store at the next finish". When git no longer holds the commit its last seal recorded, finish skips it with the no base line instead of failing.
- `writ finish` writes a git note on each commit it makes, under `refs/notes/writ`, for tools that read git notes: one JSON object with the specs the commit carries (id, title, agent ids), the seals behind each committed path, the survival result, the worktrees it folded (with their converge seals and any resolution) or skipped, and finish's exit status, read with `git notes --ref=writ show <commit>`. It holds agent ids only: no git names or emails, no prompts, no closing summaries; a note over 64 KiB drops its per path seal lists first and says so in `truncated`. Writ never reads the notes back. A note that cannot be written is one warning and never fails the finish; `--dry-run` writes none, and `writ finish --no-notes` or `[notes] write = false` in `.writ/config.toml` turns them off. With a remote, finish prints how to push them (`git push origin refs/notes/writ`). Git keeps a note on the old commit when you amend or rebase, unless you run `git config notes.rewriteRef refs/notes/writ`; writ does not change your git config.

- The auto seal hook says how it decided every file it seals or asks about: each such record in `.writ/hooks.log` carries `by`, one of `cwd`, `exact_window`, `command_text`, `window_only`, `edit_tool`, `spec_workspace` or `drain` (a deferred seal of the agent's own pending file, whatever hook triggered it). In a git worktree, a write is the work of the agent running there (`cwd`), and calls running in other checkouts are never compared with it. A seal made in a worktree goes to the spec that agent claimed in that worktree; when it claimed none there and exactly one other open spec was claimed in that worktree, it goes to that spec (`spec_workspace`, the record naming the spec's holder), and with two or more it goes to an auto spec with a line naming them. In the main checkout the rule is unchanged: the agent's own claim, else an auto spec. A Bash command Claude Code runs in the background keeps its attribution window open after it launches, so a file it writes later is still its own; the window closes at that agent's Stop or SessionEnd, or after 30 minutes, when hooks.log records `window_closed_stale`.

### Changed

- The first seal made in a git worktree, or the converge seal that folds one, marks the store as schema v4 in `.writ/version.toml`. Those seals sign fields an older writ leaves out of its hash, so writ 0.4.7 and earlier would call them tampered; instead they now refuse the store at open with "this repository uses writ schema v4; upgrade to a writ release supporting schema v4 or newer". A store with no worktree seal stays v3 and older writs keep reading it. Everyone who works in a repository, and every binary its hooks run, needs writ 0.4.8 once anyone seals in a worktree there.
- `writ doctor --survival` runs its full check about 15% faster on a store of 1,200 seals (12.4 s to 10.5 s median on this repository): line diffs and line counts hash lines with a faster hasher, and the lines a seal added are worked out once per pair of versions within a run (a bounded cache, at most 64 MB). The verdict is the same, line for line. (finding 308)
- `writ finish` resolves a second kind of conflict when it folds a git worktree: a region where the worktree's lines hold every line of main's, in the same order (what taking main's change into the worktree's copy produces). It keeps the worktree's lines, records the resolution in the converge seal, and prints it under the worktree's line, in the dry run too, for example "a.txt line 5: wt-x's lines kept, they hold main's (main seal 3f2a…, wt-x seal 9c41…)".

### Fixed

- `writ init -y` in a project that already had writ, with files changed since the last git commit, suggested "To reset: git checkout -- .", which would have reverted the hooks and instructions it had just rewritten and any sealed work not yet committed. It now points to `writ status` to see which changes are sealed work and suggests no git command. (finding 293)
- `writ doctor` said the writ managed hooks and agent instructions were "older than this writ" even when a newer writ had written them, and offered `writ init -y`, which would rewrite them for the older writ. `writ init` now records its version in `.writ/version.toml` (`generated_by`), and doctor says which side is newer: written by a newer writ, it says so and asks a person to upgrade writ, with no `writ init -y`; written by an older one, it says older and offers `writ init -y`; changed since this writ wrote them, it says that. A project set up before this release reads as written by an earlier writ.
- `writ spec done` inside a git worktree said "not a writ repository": its survival check opened the store from the worktree's top. It now finds main's store the way every other command does. (finding 296)
- Sealing a file in the main checkout was refused for "dropping" lines that a spec in a git worktree had sealed in the same file, although those lines live in the worktree. A seal is now held only to the sealed lines of specs whose work is in the same checkout. (finding 298)
- When the git commit at the end of `writ finish` failed after a worktree had been folded (for example with no git user set), the retry said nothing about that worktree, its commit body had no "Converged worktree" line, and a later conflict line named the fold's own converge seal as main's change. A converge seal now stays pending until a commit carries it: the retry reports the worktree as committed and its commit body names the converge seal, and a conflict line names the newest seal of main's own that changed the path. (finding 299)
- `writ finish` listed the files of a done spec in a skipped worktree as "sealed under specs that are not done yet". It now says "Left out: in a worktree that was skipped" with the worktree and the reason, for example "d.txt (spec slv): its worktree wt-live was skipped, live claim". (finding 300)
- `writ finish` prints its worktree lines in one "Worktrees" block on stdout, each naming the worktree's directory, says "committed what it sealed" for a converged worktree, says how to clear a conflict ("in ../wt-x, take main's a.txt line 5 into your copy and seal it, then finish again"; a sealed edit cannot be rebased), shows no base hash in the dry run, and ends with one plain line on stderr when it skipped a worktree, for example "finish committed 3 spec(s) and skipped 1 worktree(s): wt-x (a.txt); see the lines above", still exiting 1. A spec claimed by a running process shows as "claimed by a running process" rather than "possibly abandoned".
- `writ finish --dry-run` planned each worktree against main as it stood, so two worktrees that changed the same lines of a file (each fine against main) both read "would commit" while the finish then skipped one. The dry run now plans each worktree against main as the worktrees before it would leave it, and names the same skips as the finish. (finding 303)
- `writ finish` read the git identity only from git config and failed "git user not configured" when `GIT_AUTHOR_NAME`, `GIT_AUTHOR_EMAIL`, `GIT_COMMITTER_NAME` and `GIT_COMMITTER_EMAIL` were set, which `git commit` accepts. It now takes the author and committer the way git does, from those variables first and git config second, and when neither has them the error names both ways to set them. (finding 304)
- `writ finish` skipped a whole worktree as "merging it would drop N sealed line(s)" when one spec there had removed a line another spec there sealed, on purpose (its seal held the line in its recorded base). Such a removal is no longer counted as a loss when the worktree is folded; survival still judges it by its own rule when finish commits. (finding 305)
- `writ status` listed git worktrees as workspaces named `wt-wt-<id>`, kept a worktree "ready to converge" after `writ finish` had committed it, and advised `writ converge-all`. Status now shows git worktrees in their own Worktrees block, one line each with its id, its directory relative to the main checkout, its branch, how many paths it sealed and where its work stands (ready with its done specs, committed in the commit that folded it, skipped with the reason the last finish recorded, nothing new, or gone with done work the next finish still folds); they never appear as workspaces, and status gives no converge-all advice for them. `writ status --format json` carries the same list as `worktrees`, always present. (findings 301, 302)
- `writ doctor` told everyone to run `brew upgrade writ`, however writ was installed. Its upgrade line now names the tool that owns the running binary, worked out from where the binary lives: Homebrew `brew upgrade writ`, pipx `pipx upgrade writ-vcs`, uv `uv tool upgrade writ-vcs`, a Python environment `<its python> -m pip install -U writ-vcs`, a cargo build "rebuild it from your writ clone", and anything else "upgrade writ with the tool that installed it". The fix that removes a duplicate writ also knows pipx (`pipx uninstall writ-vcs`) and uv (`uv tool uninstall writ-vcs`). (finding 307)
- `writ handoff --commit <sha> --format receipt` (and `--format pr`) said "survival was not recorded" for a finish commit you amended afterwards, because the receipt record is kept under the sha finish made. When a commit has no record, writ now uses the one record whose commit has the same tree and the same parent tree (an amend that changed only the message or identity), and says so: "receipt recorded on 3f2a91c0, amended to 9c41d2e7". An amend that changed any file is not matched. (finding 309)
- `writ finish` could reset a shared file in the working tree and lose work. When two done specs had sealed a file, finish merged them and wrote the merge over the file, dropping lines that in progress specs had sealed later, and then listed the file as sealed under those specs with "the same content". Finish now leaves a file alone when it holds work the done specs did not seal, commits the merge from the store, and names each later seal that stays uncommitted. It says "same content" only when the bytes are equal. (finding 311)
- When main and a git worktree changed a file's last line differently, `writ finish` named the line after it ("a.txt line 6" in a five line file). It now names the line itself, and the last lines when several were replaced ("lines 4 to 5"). (finding 316)
- `writ seal --spec <spec> --paths <file>` on a file whose newest seal, with the same content, is on another spec said "nothing to seal: ... the state is already clear" and exited 0, so the work stayed on the wrong spec. It now moves the file to the named spec and says "sealed <id> under <spec>: same content as seal <other> (spec <other spec>)". When `--spec` is given and nothing is sealed, the seal exits 1, unless each file's newest seal is already on that spec. The auto seal hook never moves work this way. (finding 310)
- When the writ a hook runs cannot read the store, because the store's schema is newer than that writ, the hook no longer exits without a word. After an edit it gives the agent one line naming the file, the schema and the upgrade for that binary, and its hooks.log record says `refusal: schema` with the file and the binary's path. A 0.4.7 hook on a schema v4 store still says nothing, because that release cannot change. (finding 313)
- `writ doctor` said "fast checks clean" and `next: nothing to do` while hooks.log showed hook runs that could not read the store and their edits were unsealed. It now raises a red `version_skew` finding: "a hook ran writ <version> at <path>, which cannot read this store (schema v<N>); <count> edit(s) since <time> were not sealed: <files>", followed by the upgrade line for that binary's installer. The fix is for a human, and `next` names it. A refusal older than the last seal is not reported. (finding 314)
- `writ status` showed a git worktree whose only specs are still open as "nothing new". It now reads `waiting: <N> open spec(s)`, and in JSON `{kind: "waiting", open_specs: N}`. (finding 315)
- An auto spec's title and its seal's summary could name a file the seal did not hold. A Bash call that rewrote a file with the same bytes counted it as written, so you got "auto: Bash 2 paths: app.txt, same.txt" on a seal of app.txt alone. The title and summary now name only the files with a change. (finding 306)
- `writ finish` could say an open spec's seal "sealed it later, and that stays uncommitted" when that seal was older than the content it committed and the working tree matched the commit. It now names only an open spec's seal made after the committed spec's own seal of the file. (finding 318)
- The commit `writ finish` adds to `refs/notes/writ` showed libgit2's message "Notes added by 'git_note_create' from libgit2" in `git log --all`. It now reads "writ: note for <commit>". (finding 321)
- `writ finish` committed main's work and said nothing about a git worktree holding edits no seal covers (an agent edited it with no writ hook running, for example because writ's generated files were never committed). Finish now skips such a worktree whole, in the dry run too, with one line under Worktrees, for example "worktree wt (../wt) has 2 unsealed change(s) no seal holds; no writ hook runs there (.claude/settings.json is not in it); seal them there, then finish again", and exits 1. None of its files reach the commit. (finding 320)
- A git worktree made before writ's generated files were committed runs no writ hooks, so an agent's edits there were never sealed, and `writ status` showed that worktree as "nothing new" while `writ doctor` stayed clean. `writ status` now shows such a worktree as `unsealed: N change(s) no seal holds`, and adds that no writ hook runs there when `.claude/settings.json` is missing (JSON: `{kind: "unsealed", changes, no_hooks}`). `writ doctor` raises a red `worktree_unsealed` finding naming the worktree and the count, with a fix for a person: commit the generated files on main and check them out in the worktree. `writ finish` still commits main's work while that finding stands; it skips the worktree. `writ init` says, while its generated files are uncommitted, that a git worktree made before you commit them runs no writ hooks.
- `writ doctor`'s fix for a worktree that runs no writ hook could name files the main checkout does not track, so git refused it, and it assumed the worktree was made before writ's files were committed. The fix now only handles writ's hook settings (`.claude/settings.json`): it checks them out when main tracks them, commits and checks them out when main has them uncommitted, and copies them into the worktree when git ignores them. It never names another file and commits only that one, so work you have staged stays staged. The finding's message names the count and the settings file and no longer lists every generated file. A worktree file whose bytes equal main's committed content is no longer counted as an unsealed change, and `writ status` no longer refreshes a worktree's git index while reading it.
- After `git merge main` in a git worktree, `writ finish` skipped the worktree as having "unsealed changes" in files the merge brought in, although they held exactly main's committed content. A worktree file whose bytes equal main's committed version no longer counts as unsealed. (finding 326)
- The line `writ finish` prints for a worktree it skipped on a conflict said "take main's a.txt line 5 into your copy and seal it", but the worktree's spec was usually done, so a plain seal there belonged to no spec and the next finish skipped the worktree again. The line now names the command and the spec, for example "seal it with `writ seal --spec s1 --paths a.txt`, then finish again", and once main's lines are in the worktree's copy the next finish folds it. (finding 325)
- When `writ seal --spec <spec> --paths <file>` moved a file to a spec, its "same content as seal ..." line could name a spec's older seal whose content differed, when the content really came from a later seal with no spec. It now names the seal that holds the content, and says "no spec" when that seal has none.


## [0.4.7] — 2026-12-26

### Fixed

- After writ refused to seal a file because the edit drops lines another agent sealed (or lines the writer's own spec sealed earlier while another agent worked on the file), `writ doctor` said nothing about the refusal. It reported the file as `left_out`, told any agent to run the fix, and the fix was the same seal writ refuses, so every doctor run printed it again. When the owner of the lines still held its claim, doctor said "fast checks clean" instead. Doctor now reports a `seal_refused` finding (yellow) for each file whose newest refusal has no seal of that file after it: it names the writer, the lines the file on disk drops, whose they are and from which seal, and says that finish commits the sealed version and leaves the removal out. The fix is the refusal's own line, `writ seal --paths <path> --auto --allow-removals <path>`, for the writer or a person, not for any agent, because it records the removal on purpose; the message names the other way out, merging the lines back and sealing again. Doctor reads the refusal from `.writ/hooks.log` and `.writ/security/events.jsonl` and writes nothing. No `left_out` or `unsealed_at_risk` finding is reported for that file while the refusal stands, and doctor's next action is that fix rather than `writ finish`. Any later seal of the file, by anyone, clears the finding. (findings 241, 248)
- The doctor info line "writ watch is not running while N identities hold live claims here" no longer counts a writer whose only seal was refused. (finding 247)
- A `hook_killed` finding stayed after its file was sealed, and its fix named only the identity whose hook was killed, even when that identity had finished and was gone. The finding now covers only the files the killed hook named that still have an unsealed change, so a seal of the file by anyone clears it. When the identity holds no open claim, the finding says a human may seal the files and its fix is `writ seal --paths <paths> --auto`, which a person can paste. (finding 242)
- The stale claim message says "(this host)" after the host name when the claim was taken on this machine, so a reader knows writ checked the process itself. (finding 245)
- The override line for a seal made with `--allow-removals` after writ refused it for dropping another agent's sealed lines said "<agent> accepted <other>'s version of <file>", the opposite of what happened. It now says "<agent> kept its own version of <file> and removed N line(s) sealed by <other> after being told (seal ...)", in the seal output and the receipt. A seal that removes the sealer's own earlier lines in favour of another agent's version still says "accepted <other>'s version". Seals recorded before 0.4.7 read as they did. (finding 250)
- After a hook was killed, a file it named could be reported twice by `writ doctor`, as `hook_killed` and as `left_out`, and the `left_out` fix was offered to any agent. While a `hook_killed` finding stands, it is the only finding for its files. (finding 251)
- `writ finish` printed a cross beside "doctor: fast checks clean; survival not run", a failure mark next to the word clean. The cross now appears only when survival is red; a check mark still needs both tiers green, and every other state (survival not run, or changed since it was last green) shows a neutral dot. The doctor text is unchanged. (finding 238)
- The `writ finish` commit subject taken from an auto spec title ended with "…" when the prompt was longer than the title allows. The subject now ends at the last whole word with no ellipsis; spec titles keep it everywhere else. (finding 238)
- `writ init` said "No CLAUDE.md found — will create" and then wrote the Claude Code files without saying why. It now says, per tool, whether it was detected and from what ("Claude Code: not detected (no CLAUDE.md or .claude/)"), and names the files it writes and why ("writing CLAUDE.md, .claude/settings.json, ... because it is on by default; --no-claude skips it", or "because it was detected"). Init's output uses no dashes as punctuation. What init writes is unchanged. (finding 230)
- The `writ-seal` slash command said the default scope of a seal was all changes, the `writ-seal` skill said `--spec` was optional with one claimed spec and nothing more, and the agent instructions said a seal was "auto-scoped to your spec". All four places (slash command, skill, the workflow step and the command list in `.writ/AGENT_INSTRUCTIONS.md`) now carry one text from one source that says what `writ seal` does: `--spec` is optional when you hold exactly one claimed spec or created exactly one unclaimed one, otherwise required; without `--paths` the seal takes the spec's own files, and files no open spec owns only when the spec declares no file scope and no other agent holds a claim. A test checks the four agree. (finding 234)
- `writ init` made signing keys without saying so. It now prints one line naming the keys this run made, for example "signing keys generated for writ-bridge and for writ's convergence engine (.writ/keys)"; a rerun that makes none prints nothing. (finding 234)
- The auto seal hook sealed a file to an agent on the evidence that only its Bash command was running when the file changed, even when another agent's command had ended a moment before and was the likelier writer (a command that keeps writing after its call returns, such as one run in the background). When another agent's command ended within 5 seconds before the write, the hook now seals the file only if the running agent's command names it or the file belongs to that agent's spec (its declared scope or an earlier seal on it); otherwise it seals nothing, asks with the usual one line, and the record in `.writ/hooks.log` names the likelier writer. A lone agent still seals as before, and that record now says `by: window_only` when nothing but the running command pointed to the agent. (finding 254)
- `writ init` ends with one line saying the files it generated (.claude, CLAUDE.md, AGENTS.md, .mcp.json, .gitignore, .writignore) are yours to commit with git if teammates should have them. (finding 237)
- After a commit, `writ finish` says once, while git still lists some of those files as untracked, "N generated files are not committed; git add .claude CLAUDE.md AGENTS.md .mcp.json .gitignore .writignore if teammates should have them". Finish still does not commit them. (finding 239)
- A seal made by a person with no spec was silent: `writ status` counted nothing, `writ doctor` was clean, and `writ finish` said "Nothing to commit — no completed specs and no changes" while git showed the change. Now `writ status` counts the file and lists it under "Sealed With No Spec" with its seal; `writ doctor` reports it as `left_out` with the reason "sealed with no spec" and a fix that adopts it into a spec (`writ seal --spec <id> --paths <file>` now takes a named file that a seal with no spec holds), for the person who sealed it or a human; and `writ finish` lists it as left out with the same reason and says "nothing to commit" only when nothing sealed waits. Finish still does not commit it. (finding 253)
- When a file was sealed by a completed spec and then sealed again by a spec still in progress, `writ finish` committed the later, unfinished content with the completed spec. It now commits the completed spec's own last sealed content, says so in one line ("<file> committed at spec <done>'s sealed content; <open spec> sealed it later, and that stays uncommitted"), and leaves the later content in the working tree. If that content cannot be produced, the file is left out with the reason. `--strict` still refuses instead. (finding 249)
- Survival no longer says "none lost" from stale data after git HEAD moves. Before this release, an incremental `writ doctor --survival` audited only open specs and specs sealed or committed since the last green run, so lines that a `git pull`, a merge or a `git commit --no-verify` removed from long committed work were never checked again: on a copy of this repository with 300 lines cut from one file that way, the incremental run said green while a full run found 10 sealed lines lost. Survival now keeps an anchor from the last green run with no notes in `.writ/survival_anchor.json`: the seals and committed specs it saw, the git blob of each path, and the lines each committed spec relied on. A later run audits again every spec whose paths changed at HEAD and no longer hold those lines, and runs in full when writ is upgraded, an ignore file or the accepted removals change, a seal it saw is gone, a committed spec is reopened, or there is no git repository. Removing `.writ/survival_cache.json` still forces a full run, and `writ doctor --survival` now says which run it made (cached, incremental, or full and why), in its output and as `survival_run` in JSON. On this repository (773 seals) an incremental run after one seal takes about 2.0 s, down from 2.9 s, and a full run about 8 s; the budgets are now 5 s for an incremental run and 12 s for a full one. After `writ gc run --committed`, `writ doctor --survival` stopped with "object not found" on the first seal gc had removed; it now runs, checks the seals that remain, and says in an info note how many the history names that gc removed. (findings 260, 261)
- After `writ gc run --committed`, `writ log --all` stopped with "object not found" on the first seal gc had removed. It now lists every seal that remains and says on stderr how many the history names that gc removed (recorded in `.writ/gc-log.jsonl`) or that are gone with no gc record; with `--format json` stdout is the log alone. It also reads each seal once, so on this repository (836 seals) it takes 0.04 s instead of 0.55 s. Survival treats a seal gc recorded as known: the note stays, the run stays incremental and its anchor is kept, and only a seal gone with no gc record forces a full run. (finding 262)
- After `writ gc run --committed` removed every seal of a committed spec, a hand commit (`git commit --no-verify`, a pull, a merge) that dropped that spec's lines read green, because survival had no seal left to check them against. Survival now judges such a spec against the lines its last green run recorded and reports each missing one as lost, naming the spec's newest seal gc removed; when no green run ever recorded them, every run says "N specs' seals are gc archived; their lines were not checked" instead of a silent green. (finding 271)
- A hand commit that dropped a sealed line from a file git had but writ's baseline did not (committed by hand after `writ init`) read green when `writ finish` committed the seal in the same second as the seal itself: survival took that finish commit, which already held the line, as the file's base, because git records commit times in whole seconds. Survival now skips any base that equals one of the spec's own sealed versions and reads the commit before it, so the dropped line is lost, red, on the full and the incremental run. (finding 272)
- `writ gc run --committed` said "0 seal(s) archived to gc-log.jsonl" after archiving seals, because it printed the number of lifecycle transitions instead. The message, `seals_archived` in its `--format json` output and the Python gc result now give the number of seals it archived. (finding 273)
- Once `writ gc run --committed` had removed every seal the history reaches, `writ doctor --survival` said "survival not run" right after a full run, and the next run reported its kind as cached under that same headline. The run is now dated by the newest seal still in the store and says what it found, for example `survival green as of <seal>`; a store with no seal at all reads "survival green; no seal in the store yet". (finding 274)
- A claim taken by a process whose parent had exited (run detached, under nohup, launchd or systemd, or as a container's first process) recorded no pid, so `writ doctor` could never prove its holder gone. With no session process above it, a long lived caller such as the Python API or the MCP server now records its own pid and start time; a plain `writ` command still records none, since it exits as soon as it claims. (finding 275)
- A refusal record in `.writ/security/events.jsonl` had one `specs` field that meant the writer's own spec for one kind of refusal and the protected spec for another, and the receipt printed it as "specs <id>" either way. Each `seal_refused` record now also carries `own_spec` (the refused writer's spec) and, for a refusal about lines, `protected_specs` (the specs whose sealed lines were kept: the other specs when another agent's lines would be dropped, the writer's own when its own earlier lines would be). The receipt line reads "on <own_spec>, would drop lines of <protected_specs>"; a record written before 0.4.7 keeps its "specs <id>" wording and adds "(spec meaning not recorded)". `specs` is still written. (finding 226)
- `writ seal --spec <id>` on a spec whose record exists but cannot be read (half written or corrupt JSON) said "spec not found". The CLI, the MCP `writ_seal` tool and the Python API now refuse with "seal refused: the record of spec '<id>' could not be read (<file>: <error>)" and write nothing. Commands that do not seal, such as `writ spec show`, `spec done` and `spec claim`, say "the record of spec '<id>' could not be read (<file>: <error>)". (finding 227)
- The Python `Repository.seal` and `seal_with_check` sealed under a `spec_id` that had no record, where the CLI refuses. They now resolve `spec_id` the way `writ seal --spec` does (id, id prefix or slug), refuse an unknown one with "spec not found", and write nothing. A slug or id prefix passed as `spec_id` now seals to the matching spec's real id, where before it made a seal under a spec id with no record. (finding 257)
- `writ status` printed TOON to a person at a terminal, because `writ init` writes `[output] format = "toon"` into every project. At a terminal with no `--format` flag and no `WRIT_FORMAT`, `writ status` now prints the human layout; piped, or with a format given, it is unchanged. (finding 236)
- `writ log` showed "status: InProgress" for the seal of a spec that was done. A seal keeps the status it was made with; when the spec's status is now different, the line says so: "status: InProgress (at seal time; spec s1 is now complete)". (finding 236)
- The hooks `writ init` wrote into `.claude/settings.json` pinned the path of the writ that ran init, so a settings.json committed on one machine ran a path that did not exist on another, and edits there were not sealed. Every hook command now finds writ when it runs: `WRIT_BIN` when set, then the `writ` on PATH, then the usual install locations in order (`/opt/homebrew/bin`, `/usr/local/bin`, `/home/linuxbrew/.linuxbrew/bin`, `~/.local/bin` for pipx, uv and `pip --user` on Linux, `${CARGO_HOME:-~/.cargo}/bin`, `~/Library/Python/3.*/bin` for `pip --user` on macOS, and the `.exe` names Git Bash finds on Windows). The command is one line of POSIX sh in settings.json, the same on every machine. When no writ is found the hook prints "writ: not found on PATH or in the known install locations; this edit was not sealed; install writ or run writ init" to stderr and exits 0, so it never fails the tool call. The start hook's "Note: this session runs X; writ init ran Y" line is gone; `writ doctor` instead prints a `[hooks]` note when the writ the hooks would run is a different version from the one running doctor. `writ doctor` reports hooks in the pinned form an older writ wrote as `version_skew` with the fix `writ init -y`, which rewrites them. (finding 233)
- `writ finish` with no completed spec staged a different list of files than its dry run printed, and could commit "writ: no changes (0 files)" with a file in it: after `writ init` and a hand commit of `.gitignore`, the dry run offered `.gitignore` (already committed) and the commit staged `.writignore` instead. Finish now asks git once for the files a commit would hold (changed or untracked, never ignored), leaves out the generated files git does not track (they are yours to commit), prints exactly that list in the dry run, stages exactly it, and counts it in the subject ("writ: changes not in any seal (1 file)" when nothing is sealed). An empty list is "Nothing to commit", said once, and HEAD does not move. `writ status` no longer lists a file `writ init` generated as a change when git has it committed and unchanged. (finding 255)
- A file inside a git worktree or another repository nested in the project (Claude Code puts its worktrees at `.claude/worktrees/<name>`, and nothing ignores them by default) was sealed by the hook or by `writ seal --paths` as this project's own path, listed by `writ status` as pending, and committed onto the main branch by `writ finish`, although git itself never stages it. A path inside a directory that holds its own `.git` is now never sealed, pending or committed here, the same as a path git ignores (`.gitignore`, `.git/info/exclude`, the global excludes). The hook records each skip in `.writ/hooks.log` with its reason (`ignored` or `nested repository`), and a hook firing whose every path was skipped no longer leaves an empty auto spec behind. (finding 263)
- An auto spec, the one the hook opens when an agent edits with no spec claimed, was titled from the first sentence of the user's last prompt, so whatever was typed in chat ("ugh my landlord called again, anyway.") became the spec's title and slug, the `spec done` summary, the `writ finish` commit subject and the receipt line in git history. An auto spec is now titled from its work, the words its first seal uses (`auto: Edit app.txt`, or `auto: Bash 2 paths: a.txt, b.txt`), and the commit subject drops the leading "auto: " so it reads "writ: Edit app.txt". The hook no longer keeps the prompt anywhere under `.writ` and removes a prompt an earlier writ kept there. `writ spec add -s "<summary>"` is accepted, the same as the positional summary. (finding 270)

### Added

- `writ restore <seal> --paths <file>...` writes only the named files from that seal and leaves the index, HEAD and every other file as they are, so one file can be taken back without losing other work. A file the seal does not hold refuses the whole command, and nothing is written. An empty list is an error that says to name the files or leave the list out to restore the whole seal. Python `Repository.restore(seal_id, paths=[...])` and the MCP `writ_restore` tool take the same list. When writ refuses a seal because the edit drops lines another agent sealed, the refusal now names this line: `to get their version back: writ restore <seal> --paths <file>`. (finding 244)

### Changed

- `writ restore --paths` asks for confirmation only when stdin is a terminal; otherwise it runs, because the command names every file it writes. A plain `writ restore` still asks unless `--force` is given. (finding 244)

## [0.4.6] — 2026-11-27

### Added

- `writ doctor` reports a hook that Claude Code killed before it finished: a `hook_killed` finding (yellow) for each hook run since the last finish that has a start record in `.writ/hooks.log` and no end record, unless its process is still alive. The finding reads "hook killed before it finished: <tool> for <identity> at <time>" and its fix is the seal that never happened, `writ seal --paths <paths> --auto --agent <identity>`, for that identity only. A run that named no path, or whose records name no writ identity, has no fix to paste. The count agrees with the stranger kit's on every saved log: 20 of 20, and 30 of 30 with 1 to 10 end records removed. Doctor's full fast check took 70 to 73 ms on the writ repository (5,805 hooks.log lines). (finding 213; da913d0)
- `writ doctor` prints an info line, never a finding, when no `writ watch` runs and more than one identity holds a claim whose process is alive: "writ watch is not running while N identities hold live claims here (...)". A `writ watch` in the foreground now records `.writ/watch.pid`, so doctor can see it. (finding 215; da913d0)
- `writ doctor` prints an info line, never a finding, naming the paths git tracks that a line written by hand in `.writignore` hides from writ: "N path(s) git tracks are hidden from writ by a .writignore line (...)". That stays the user's choice; writ seals none of their changes and `writ finish` commits none. (finding 210; 88d255b)

### Changed

- writ follows git's rule for ignored files: `.gitignore` applies only to files git does not track. A file git tracks is tracked by writ whatever `.gitignore`, a nested `.gitignore`, `.git/info/exclude`, the global excludes file or the block `writ init` copied from `.gitignore` into `.writignore` says, and the directory that holds it is walked; untracked files in that directory stay ignored. Before, such a file (on the writ repository, `scripts/bump-version.sh`, added with `git add -f` before `scripts/` went into `.gitignore`) was invisible: the hook recorded no path, `writ seal --paths` said there was nothing to seal, and `writ finish` left the change uncommitted. writ reads the path list of git's index (versions 2 to 4, or a `.git` file naming the git directory) only when a git rule ignores something, once per process while the index is unchanged. Hook latency on a clone of the writ repository, one identity making 50 edits with `bench/fleet/sim.py`, six interleaved pairs: median p50 19.8 ms before, 19.9 ms after; `writ doctor` on a copy of the writ repository, 80.4 ms before, 81.9 ms after (median of nine). (finding 210; 88d255b)
- The auto seal hook seals an identity's edits to the spec it claimed most recently. A claim records when it was taken (`claimed_at` in the spec record; taking a claim again refreshes it), so an agent that claims a second spec by hand gets its later seals there, and claiming the first again moves them back. Claims taken before 0.4.6 carry no time and keep the earlier order. (finding 217; 6759ef3)
- The `writ finish` commit subject comes from the committable spec with the most seals, ties in listed order. A spec with no seals leads only when no spec has one, and an auto spec with no seals never does ("writ changes" then). The commit subject Python `Repository.finish` writes, from the summary headline, lists completed specs the same way. (finding 216; 8c32068)
- The survival line that `writ finish` prints and the receipt records says how many added lines it checked out of how many the commit added, and where the rest were sealed: `Survival: 1 of 7 added line(s) of 1 spec(s) checked, none lost; 5 were sealed earlier under spec-a, 1 blank`. Lines whose text an earlier seal of the file already held are not checked again under the later spec; before, the line said only "N sealed line(s) ... checked", so "none lost" could cover 3 of the 248 lines a commit added and a reader could not tell. Up to two specs are named, the rest summed as "under N more spec(s)", and lines the file held before the spec are counted as such. A receipt recorded before 0.4.6 keeps its old wording. The finish that landed this change on the writ repository still printed the old wording, because that repository's hooks and finish ran the installed 0.4.5. (finding 221; 78f337f)
- `writ init -y` and `writ plan` no longer print the tip to run `writ watch`, and the `config.toml` comment no longer tells people to run it; the doctor info line above replaces it. (finding 215; da913d0)
- The full survival check (`writ doctor --survival`) and a seal's own line check build a file's seal history once per seal and once per survival run, instead of once per removed line. Decisions are unchanged: every reproduction gives the same decision hash, and the full audit report on a copy of the writ repository is byte identical. On that copy, the full survival check went from 7.1 s to 4.4 s (median of five runs, `bench/survival_timing.py`; a rerun on a fresh copy gave 4.7 s over three). A seal of a 38,000 line file with 26 earlier seals on its spec went from 30.9 s to 0.99 s (`bench/seal_long_history.py`), well inside the hook's 10 second timeout, which killed a seal of this shape (131 s when it ran to the end) during 0.4.5 work. The fix holds, but the store grew from 439 to 558 seals during the work on 0.4.6, and the full survival check on the writ repository took 7.0 s on 2026-11-27 (median of five, `bench/release_checks/doctor_timing.sh`), so it misses its 5 s budget, as 0.4.2 to 0.4.5 did; the budget stays. On one copy of that store with 559 seals, run in turn, the check took 10.0 s on the code before the fix and 6.5 s on the 0.4.6 release build. The remaining cost is the number of file changes times the length of each file. (finding 214; b3c52c9)
- The stranger kit no longer reads Claude Code's `api-request-blob` transcript records (written by Claude Code 2.1.302 and later) as events, and counts one edit per tool use. Those records replay earlier messages, so every subagent edit was counted twice and the copy, having no timestamp, was reported as never sealed. (finding 219; 025dcf5)

### Fixed

- A seal could land without its spec record, silently: when the record could not be read, the seal was written and the spec kept no trace of it, so `writ finish` did not commit its files. The seal now reads the record before anything is written and refuses if it cannot: "seal refused: the record of spec '<id>' could not be read (<file and error>); nothing was written, because a seal never lands without its spec record. Run the same command again; if it fails again, run `writ doctor`". (finding 218; 4a8d5ce)
- Two writers of the same file under `.writ` shared one temporary file name, so one could truncate the other's temporary file and publish a torn file. Each write now uses its own name. In a probe of two threads making 300 writes each of a 64 KB file while a third reads it, 292 to 299 of the 600 writes failed in every run and 1 run in 9 read a torn file; after the change, 0 and 0 in 8 runs (`fsutil::tests::f218_concurrent_atomic_writes_never_publish_a_torn_file`). This is a proven way to tear a spec record; it is not proven to be what failed `test_three_agents_some_shared_files` once on CI (macOS 14, Python 3.12). That test and `test_per_spec_two_commits`, which failed once the same way, now print the finish output, every spec record and the writ index when they fail. (finding 218; 4a8d5ce, 726c6f1)
- A seal now reads its spec record again, under the repository lock, just before saving it, so a claim made while the seal was writing its own files is kept. The fix above had widened that window. A change that lands between that second read and the save can still be overwritten (Known issues). (finding 222, first step; b5948b5)
- On Linux, the hook could ask agents about a file `writ restore`, `writ finish` or `writ converge` had just written: the file's modification time comes from the kernel's coarse clock and could fall a tick before the start writ recorded. The start is now the earlier of the process clock and the modification time of writ's own marker file, written just before the first working tree write, so both come from the same clock. Seen once on CI's Ubuntu job at 165f593; not reproduced on macOS. (finding 220; 6902744)

### Upgrade

- After upgrading, files git tracks but `.gitignore` lists appear once as unsealed; seal them or let the next finish carry them. `writ doctor` names them under `unsealed_at_risk` with the seal command; `git ls-files -ci --exclude-standard` lists the candidates in any repository (3 files on the writ repository). (findings 210 and 223; 88d255b)

### Known issues

- **Spec records are still written outside the repository lock by every command except the seal.** `spec claim`, `spec release`, `spec done`, `reopen`, spec updates and the other writers of one spec record each read it, change it and write it back. Two of them at once can lose one update (the last writer wins), for example a `spec done` summary or a claim, and a seal can overwrite a change one of them makes between the seal's last read of the record and its save, or lose its own entry in the record to one of them (the seal itself stays in the log). The test `f222_concurrent_seals_and_updates_lose_no_sealed_by` (30 seals and 60 spec updates at once) is in the tree, ignored, and failed 10 of 10 runs: every seal kept its entry, and 46 to 48 of the 60 updates were overwritten by a seal. A fix was built and measured for this release: every spec record carries a version, and every command that writes a spec record publishes the next version only if the file still holds the one it read, retrying on its own change. It passed that test 10 of 10 and lost nothing in races of claims, done summaries and seals, but on 50 identities making 5 edits each at once (`bench/fleet/sim.py`, six interleaved runs each) the slowest edit took 2,868 ms to be sealed (median of runs) against 2,674 ms without it, 7% slower, over the 5% allowed, so it is not in 0.4.6. (finding 222)
- **A refusal line in the receipt can name another agent's spec.** "Refusals in range" prints one spec id per refusal, and that id means two different things: for a refusal made by the hook it is the refusing agent's own spec, and for a refused hand typed `writ seal` it is the spec whose sealed lines the seal would have dropped. So a line such as "seal refused ... for store-builder-aaa5e8e0 (survival_check): specs auto-99a7ab40-a7944d4f" can read as if that agent was refused while working on another agent's spec. Only the wording is wrong: no seal was attributed to the wrong agent. 0.4.7 records both specs. (finding 226; seen in the 0.4.6 run with named subagents)

## [0.4.5] — 2026-10-28

### Added

- Seals are signed by default. The first time writ seals for an identity, by the auto seal hook or by hand, it makes an Ed25519 key for that identity where `writ agent register` stores keys (`.writ/keys/<id>.pub`, and `.writ/keys/<id>.enc` encrypted), under the repository lock, and signs that seal and every later one with it. A seal is never refused for signing: if no key can be made it is written unsigned with an `UNSIGNED:` warning. `writ agent register` adopts a key writ already made for that name. A key writ made proves continuity of one identity in this store, not which person or model it is; `writ agent list` ends with the identities that sign with such a key and says so, and `writ agent show` works for them. (finding 199; 70ed9d281858, fa155640a0a9 to 92a6c16b0668, 2e6b0fdbd752, b01d89eee756, ac188162770a)
- `writ verify` reports `seals_signed` and `seals_unsigned` (JSON, on the chain, on `head_chain` and on each `spec_chains` entry with `--all-chains`) and a text line "N signed (signature checked against the agent's key), N unsigned". Unsigned seals, such as those made before 0.4.5, are counted, never failures. (finding 199; ac188162770a)
- The receipt's survival line ends with "N seals, N signed" for the range. (finding 199; 3b4aeef069c8, 2882c73f7d89)
- A foreign line refusal made by the auto seal hook is recorded in `.writ/security/events.jsonl` as a `seal_refused` event, like a refused hand seal: `agent_id` (the hook identity, `<type>-<agent8>` for a second live instance of a subagent type), `specs` (the refused identity's spec), `files`, `lines` (the dropped line count), `other_agents`, `reason` `survival_check`, once per distinct refusal. The receipt's "Refusals in range" lists it, so an identity whose only seal the hook refused now appears in the receipt. (findings 203 and 204; 01ceea54c15e)

- `.writ/hooks.log` carries a start record and an end record for every hook run, and the stranger kit's collector counts hooks killed before they finished: a start with no matching end before the next start from the same process. Logs written before 0.4.5, which have no end records, read "cannot tell". Start and end records are left out of hook timing. (finding 213; c39d353fdc2e)

### Changed

- A writ command typed in a Claude Code subagent's shell, which carries the parent's environment, runs as the identity whose open hook window in that session runs it: the window's recorded command text holds `writ` and each argument in order. With one match the command runs as that identity; with none, or more than one, it runs as the parent, whose own open window counts as a match. It says so on stderr ("writ: ran as reviewer (the open hook window of reviewer runs this command; ...)"), and for the parent only when another identity in the session has a window or is a live named subagent. Applies only when the identity comes from the session alone (no `--agent`, `WRIT_AGENT_ID` or `default_agent`). (finding 202, ruling 202; ee535f9e8824)
- An auto spec's title skips prompts that begin with `<task-notification>`, `<agent-message`, `<cross-session-message` or `[SYSTEM NOTIFICATION`; `.writ/hooks.log` records them as `not_a_prompt` and the last real prompt keeps the title. The finish subject for a spec is the first sentence of its `spec done -s` summary, cut at 59 characters, when that summary differs from the title; the multi spec subject uses the first spec's phrase. (findings 190 and 208; ee535f9e8824)
- The receipt lists a refusal when its event names a spec in the finish or a path those specs sealed; the line shape is unchanged: `seal refused <time> for <agent> (survival_check): specs <ids>; files <paths>`. (finding 203; 01ceea54c15e)
- Python `Repository.verify_chain()` and `verify_seal()` check each seal against its own agent's key and return `signed` and `unsigned` counts. `verify_chain(use_convergence_key=True)` still checks every seal against the convergence engine's key, so on a 0.4.5 store, where agent seals are signed with the agent's own key, it reports agent seals as signature failures; use it only for seals the engine made. (ruling 211; 799f73fe083d)

### Fixed

- `writ finish` asked an agent to claim a file it had just merged: its write landed while two agents' commands were open. `writ finish`, `writ restore`, `writ converge` and `writ converge-all` now note each path in `.writ/own_writes/<pid>-<start>.json` before writing it and record when they end; the hook skips a listed path whose modification time falls inside that span and logs `writ_own_write`. Markers are pruned after 30 minutes. (finding 206; ee535f9e8824)
- An agent message delivered as a prompt titled an auto spec, and the finish commit subject then read `writ: <agent-message from=...>`. (findings 190 and 208; ee535f9e8824)

### Known issue in every earlier release

- **Signatures were recorded for registered agents but never checked; the hash chain was.** `writ verify` passed no key, so `verify --seal` printed `signature_valid: null` and a seal whose signature had been altered verified as valid. Each signature is now checked against the key of the identity that made the seal; a bad one prints `FAIL <seal12>: signature verification failed`, reads `INVALID` and exits 1. Content and chain hashes were always checked. (finding 209; ac188162770a)
- **A hook killed by Claude Code's 10 second timeout left no record.** Sealing a very large file with a long history of seals on its spec can take longer than the timeout; Claude Code then stops the hook, so its refusal line never reached the agent and `.writ/hooks.log` had no outcome. From 0.4.5 the start and end records make such a hook countable (above). The slow check itself is not changed in this release. (finding 213; c39d353fdc2e)
- **The stranger kit's `finish_audit.py` read 0 lines on a finish commit amended with `git commit --amend`,** because the receipt is keyed to the original hash. It now recognises an amend of a finish commit (same parent and tree), says so, and audits that commit's specs. (finding 207; ee535f9e8824)

## [0.4.4] — 2026-10-19

### Added

- A Claude Code subagent whose type is a file under `.claude/agents/` (`reviewer` from `.claude/agents/reviewer.md`) seals under that type's name, and under the spec claimed by that name, so the receipt says `reviewer` rather than a hash. A second instance of the same type, started while the first is live, gets `<type>-<first 8 of its agent id>`; each instance keeps its name for its life (first hook to SubagentStop, or 30 minutes with no hook). Built in types (general-purpose, Explore, Plan, statusline-setup, output-style-setup, claude-code-guide) and types with no file keep the 0.4.3 identity, `<parent>-<agent8>`. No new hook is registered for this. Names are shared across the repository; two instances of one type that start in the same instant can share the name, because the naming lock gives up after about 100 ms rather than delay the tool call. (finding 191, rulings 192 and 195; 2e9a48bfe72f)
- `attributed_by: command_text` on a seal and its `.writ/hooks.log` record when writ decided whose change a file was from the command text: two agents' commands were open as the file changed and exactly one of those commands names the path or its file name as a whole word. The receipt's shared file line reads "sa by alpha, attributed from the command", `writ handoff` "sa (attributed from the command)", and `writ why` adds it to that seal's line. When both commands name the path, or neither does, writ asks exactly as in 0.4.3. (findings 176 and 188, ruling 189; ac8599b18195)

### Changed

- `writ init` registers PostToolUseFailure with the same matcher and command as PostToolUse (Edit, Write, MultiEdit, NotebookEdit, Bash), and `writ uninit` removes it. Claude Code sends PostToolUseFailure instead of PostToolUse when a tool call fails; the hook handles it like PostToolUse, because a command can write files before it fails. (finding 186; ac8599b18195)
- An agent's earlier hook windows close at its next PreToolUse, UserPromptSubmit or Stop, after their changes are attributed and sealed, as the Stop sweep always did. A PostToolUse that arrives for a window already closed attributes nothing. Before, a window left open by a failed command made that agent a candidate for every file the other agent changed until its turn ended. (finding 186; ac8599b18195)
- Every ambiguous record in `.writ/hooks.log` carries `told`: true when the agent was shown the ask line, false for the end of turn sweep and late close records, which print nothing. The stranger kit's collector reports both numbers: records not attributed and ask lines shown. (finding 187; 9f4479a3313e)

### Fixed

- A failed shell command never closed its hook window. Claude Code sends PostToolUse only after a call succeeds, and 0.4.3 did not register the failure event, so a `cat` of a missing file left that agent's window open for minutes. On the three runs measured for this release, every one of 99 unattributed records had such a window among its candidates. (finding 186; ac8599b18195)
- The 0.4.3 release note and the numbers page said writ "asked" for what is a count of records writ could not attribute. 51 of the 99 came from the end of turn sweep, which prints nothing; the agents saw 5, 10 and 4 ask lines. Both now give the two numbers separately. (finding 187)
- Writ asked about writes whose command named the file while the other agent's open command did not. Those are now attributed from the command text (above). (finding 188; ac8599b18195)
- A named Claude Code subagent's edits, including its shell writes, were sealed by the hook under the parent derived identity on an auto spec, so the spec that subagent had claimed by name held none of its work and the receipt credited a hash. (finding 191; 2e9a48bfe72f)
- A named agent's own hand seal of files the hook had recorded as ambiguous was refused, because the ambiguity named its hook identity rather than its name; the only command that worked sealed under the derived identity. The hook now uses the same name as the hand seal. (findings 193 and 194; 2e9a48bfe72f)
- `writ init -y` did not refresh an existing writ block in AGENTS.md when Codex was off, so after an upgrade AGENTS.md kept the old instructions. An existing block is now refreshed in place either way, the text around it kept; a stale block reads `version_skew` on AGENTS.md until the rerun; an AGENTS.md with no writ markers is still left alone when Codex is off. (finding 184; 8e8e9495414e)

### Upgrade

- Run `writ init -y` once in each project after upgrading. It adds the PostToolUseFailure hook and refreshes the AGENTS.md block. Until you do, `writ doctor` reports `version_skew` on `.claude/settings.json`, and on AGENTS.md when its block is stale.

## [0.4.3] — 2026-10-17

### Found and fixed before release

- In the second exit run (freeze 3), one agent's hand seal replaced the other agent's sealed tests in tests/test_models.py (seal e8970c1acb67 over 824769147a89) with no refusal and no line to anyone, because hand seals had no check against other specs' sealed lines. Both agents then closed their specs on "fast checks clean" while the survival tier was red. Finish refused correctly and no line was lost, but the agents were never told. Found during release testing and never shipped: hand seals and `spec done` now refuse in that state (above). (finding 180)

- In the exit run on the first 0.4.3 build, the auto seal hook recorded a false sentence. One agent's Write was sealed. Twenty seconds later another agent's Bash command overwrote the file with a version that dropped 38 of those sealed lines; whose write it was could not be told (ruling 160). On the first agent's next tool call, the hook's retry of queued paths sealed the overwrite under the first agent's spec, using the own-rewrite allowance (finding 144). Seal 5d266561d99c therefore says "claude-code-de5d removed 38 own line(s) from app.py on purpose after being told". The agent was never told, and the lines were not its removal. No line was lost: the other agent merged by hand from the first agent's seal. Fixed: a retry, Stop or SessionEnd seals a queued path only when the file's latest write falls in no other agent's command; an ambiguous path is never retried; a retry never uses the allowance. When the hook does use it for an agent's own fresh edit, the record says "rewrote N own line(s) in its own edit, recorded by writ's auto seal", never "after being told". (finding 173)
- An auto spec that never got a seal is removed at SessionEnd, so no receipt lists "0 seals". (finding 174)

### Added

- Auto seal through Claude Code hooks. `writ init` installs one hook command, `writ hook`, on PreToolUse (Bash), PostToolUse (Edit, Write, MultiEdit, NotebookEdit, Bash), UserPromptSubmit, Stop, SubagentStop and SessionEnd. After each edit it seals exactly the edited path under the agent's own claimed spec. An agent with no spec gets one on its first edit: `auto-<key>`, titled from its first prompt line. The hook always exits 0, never seals another agent's pending path, and writes every firing to `.writ/hooks.log`. Auto seal shrinks the window in which an edit is unsealed to the hook's latency; it does not make an overwrite between an edit and its seal impossible. On a clone of writ's own repository (release build, one agent), the hook returns in p50 97 ms, max 156 ms, and the edit-to-seal window is p50 89 ms, max 150 ms.
- A subagent spawned by the Agent tool gets its own identity, `<parent id>-<first 8 of agent_id>`, and its own auto spec, which names the parent. This needs no `WRIT_AGENT_ID` and no template line. A writ command the subagent runs by hand in Bash still resolves to the parent's identity, because Claude Code gives subagents the parent's environment. (finding 131)
- An edit that drops lines another open spec sealed is not auto sealed. The agent is told once, in its next context, as one line naming the path, the other agent and the fix: `writ seal --auto --paths <path>` keeps its version, or it can put the lines back and its next edit seals itself. (findings 141, 145)
- When the repository lock is busy, the hook waits at most 200 ms (`[hooks] lock_wait_ms` in `.writ/config.toml`). It then leaves the path pending, and the agent's next hook seals it, as does Stop or SessionEnd. Stop seals a touched path whose content changed after its auto seal. SessionEnd closes the session's auto specs: it records the count and span of their seals and writes no summary. A spec the agent closed with `writ spec done -s` is left alone. (ruling 149, finding 151)
- Edits made through Bash are auto sealed too. Under bypass permissions, Claude Code steers agents to `sed`, heredocs and scripts, so the edit tools' hook alone never fired (finding 153). The ambiguity line names the agents whose commands were running. A PreToolUse hook on Bash records the tree's stat signature; the PostToolUse hook seals the paths that call changed, under the agent's own spec, with the summary "auto: Bash <paths>". A path belongs to the agent whose Bash call was running when its mtime says it was written. When two agents' calls were both running, nobody's seal takes the path: each agent is told in one line, with `writ seal --paths <path> --auto` to use if the change is its own. With no usable mtime (`cp -p`, a checkout), the call owns the path only if no other agent's call overlapped it. The unsealed window over a Bash edit is reported as an upper bound: at most from the call's start to its seal. Stop seals what a missing Post left. (rulings 155, 160)
- A pasted `writ seal --paths <p> --auto` clears the state in every state it can be printed in. With no spec at all it opens the agent's auto spec. After the agent closed its auto spec it opens `<id>-followup`, which records the spec it `continues`; the closed spec keeps the agent's words. One ambiguity line covers all of a call's ambiguous paths, comma-separated (`--paths a,b`). A subagent's line carries `--agent <parent>-<agent8>`, because its shell resolves to its parent. A hand-typed fix from the parent's shell seals as the one subagent candidate; with several, it is refused and each `--agent` form is named. (finding 168)
- An ambiguous path is sealed only by one of the agents whose commands could have written it. Another agent's seal of it, hand or `--auto`, is refused with one line naming them. `writ doctor`'s left_out finding for it names them, is not for any agent and not for a human, and its fix is `writ seal --paths <p> --auto` for one of them. (finding 169)
- An auto spec's title is the first sentence of the agent's prompt; if that is long, it is cut at a word boundary under 60 characters with "…". (finding 170)
- `writ spec done` claims the one unclaimed spec the agent created, as its first seal already does. (ruling 157)
- `.writ/hooks.log` writes each record with a single append, so concurrent hooks never interleave a line. (finding 154)
- `writ seal --auto`: writ writes the summary (`auto: seal <paths>`) and prints no advisories.
- `writ log` collapses consecutive auto seals of one spec into one line, with the count and span; `--format json` keeps every seal.
- The receipt. Each commit `writ finish` makes carries a body built only from writ's records: one line per spec (agents, seal count, and the agent's own closing words, or "no summary from the agent" with the seal count and span), each file two committed specs sealed and how it resolved, overrides in the seal's own wording, seal and finish refusals in the range, and the survival line last. The body is under 40 lines. `writ finish --receipt <path>` writes the full version as markdown for a PR description. `writ handoff --format pr` prints the same thing, `--format receipt` prints the commit body form, and `--commit <rev>` rebuilds either one for an earlier finish commit. The range and survival numbers of each finish are kept in `.writ/receipts/<commit>.json`.

### Changed

- A seal is cheaper, and so is waiting for one. On a 1,000-file repository, a one-path seal takes p50 53 to 58 ms, down from 167 to 220 ms. With 50 agents sealing 20 times each at once, every seal now lands: p50 837 ms, 0 lock timeouts, 19.6 s total. In 0.4.2 that run had p50 7.9 s, 480 of 1,000 seals failed on the lock, and it took 158 s. `bench/fleet_bench.py` prints these numbers. The changes: the per-seal storage check no longer decompresses every object, the stuck-file check compares git object ids instead of hashing HEAD blobs, a named-path seal no longer walks the tree, opening a repository no longer takes the lock, and lock waiters block in the kernel instead of polling. (finding 158)
- On macOS, store writes call `fsync(2)` instead of `F_FULLFSYNC`. The ordering is the same: data is on disk before each rename, as `sync_data` gives on Linux. The drive's write cache is no longer forced, so a power cut can lose the last seconds of seals. Git takes the same exposure for its loose objects, which it does not fsync by default. Set `[store] full_fsync = true` in `.writ/config.toml` to get the old behaviour back. (finding 158)
- The generated CLAUDE.md and AGENTS.md block, the SessionStart echo and the settings instruction are now five lines with no mandatory command: in Claude Code, writ seals the edits it can attribute and asks about the rest; `writ context` shows state, `writ spec done -s` records the agent's own summary (optional), and agents act on doctor findings not marked for a human. `.writ/AGENT_INSTRUCTIONS.md`, for hosts without hooks, keeps the hand workflow. A fifth line says that when writ cannot tell whose change a file is, it asks with one line and the agent runs that command. The first line reads "In Claude Code, writ seals the edits it can attribute and asks you with one line about the rest; in other tools, seal with `writ seal -s "<summary>" --paths <files>`". In the exit run, writ asked about more writes than it sealed, so "sealed automatically" was not true. (ruling 175) The sealing sentence names the tool it holds in, because AGENTS.md is read by Codex and other tools that have no writ hook yet. (finding 146)
- Every agent-facing seal (a hand seal, the hook, Python, MCP through the CLI) refuses to record the removal of lines another open spec sealed. The refusal is one line naming the file, the other agent, its spec and seal, and the number of lines, with two ways out: merge their lines back and seal again, or `writ seal --paths <p> --auto --allow-removals <p>` to record the removal on purpose ("accepted <agent>'s version ... after being told"). The hook and a hand seal print the same line for the same state. Removing a spec's own lines behaves as before. (finding 145 closed, ruling 181)
- `writ spec done` checks survival of the closing agent's own specs against the files on disk, fresh, never from a cached green. It prints the check's time, and refuses while any of their sealed lines are missing, naming the file and, when another spec's seal removed the lines, that agent and seal. If the check cannot finish within 5 s it refuses with "survival not run". It never offers `--force`. (ruling 181)
- Both checks are on for every agent-facing surface. Writ's own test fixtures turn them off with `[seal] foreign_line_check = false`, a setting `writ init` never writes. While it is set, `writ doctor` and `writ context` show a yellow `seal_check_disabled` finding for a person, each seal records that it was made with the check off, and the receipt says how many were. With the key set, a finish can commit a closed spec while an open spec's sealed line is missing from disk and survival reads green: open specs are not audited at finish, and spec done's check is off too. That is what the yellow is for. (ruling 183)

### Fixed

- `writ doctor --survival` could say "safe to finish" from its cache while a full run did not. A run with notes moved the incremental bound forward, so later runs stopped auditing the committed specs that carried those notes. Since 0.4.1, the warm "safe to finish" could therefore be false. Now a run with notes does not move the bound, specs with notes or info lines are audited again on every run, and a change to the root ignore files triggers a full run. (finding 136)
- The "override captured another spec's version" note no longer names a seal made after the override as its source. Order comes from the store (parent links and recorded content), and timestamps decide only when the store records no order. A captured override on a spec that a finish has committed is history, whether or not `--accept-removals` was passed. After notes, the headline says "a person decides". (finding 136)

## [0.4.2] — 2026-10-12

### Fixed

- The seal-tree merge in `writ finish` takes a seal built on another spec's version without a conflict when its content carries that spec's work: it keeps a distinctive line of an earlier seal of that spec and lacks every line a later seal of that spec replaced (those lines being that spec's own, not base text). Before, a descendant that deleted a block the other spec had relabelled conflicted and the survival check refused (sprint 4, `test_adoption_gates.py`). A rewrite whose content lacks the other spec's lines still conflicts and finish still refuses, whatever base the seal recorded. (finding 115)
- A sealed file that git and writ both ignore (and HEAD does not hold) gets its info note on the first `writ doctor --survival`, not only after a finish. `writ finish` no longer lists it under "Sealed but NOT staged"; it prints the same note as doctor (the seal stays as history; delete the file and `writ seal --paths <path>` to retire it). (finding 113)
- The info note for a sealed file that git and writ both ignore also shows while its spec is still open, with the same text. (finding 123)
- A seal that recorded the deletion of such a path retires the note: `writ doctor --survival` and `writ finish` are silent on it afterwards, before and after a finish, and the deletion seal is never cited as sealed-but-ignored. (finding 116)
- `writ doctor --survival` full run on writ's own store: 5.7-6.4 s down to 3.4-4.2 s (each path's seal history is read and diffed once, not once per spec); incremental and cached runs unchanged.

- Every doctor finding carries `anyone_may_fix`: true when the printed fix is one any agent may run, including an agent whose spec the finding is not about, because writ has checked it is safe. It is false when the fix needs a human, when it changes something outside the repository (a writ install, accepting lost objects), or when it touches another agent's live claim (one writ cannot prove dead). A stale claim whose holder is proven gone now says the holder has exited and that any agent may run the fix. Pending edits on a live claim (`unsealed_at_risk`, and `left_out` files a live claim sealed or scoped, finding 118) are the holder's: the holder sees its seal, another agent sees who should seal them and no command. `writ doctor`, `writ context` and the doctor notice after seal and spec done print who may run each fix; the brief line counts the fixes any agent may run. Every generated instruction surface gains one step: when context or doctor shows a finding whose fix is not marked for a human, run that fix, including for findings about other agents' specs. A second run of such a fix exits 0 and says the state is already clear: `spec release --stale` on a released claim, `seal --paths` on files with no unsealed change. (findings 114, 118)

- A seal refused because a finish committed its spec prints exactly one command, with the refused seal's summary and paths filled in: `writ spec add "<title> (follow-up)" --id <spec>-followup --claim && writ seal -s "<summary>" --spec <spec>-followup --paths <paths>`. No choice is offered and nothing suggests reopening. The same refusal now covers a seal without `--spec` whose agent's newest spec was committed (before, it said "No active spec" and never named the committed spec). Pasting the command twice is safe: the second run says the state is already clear. The follow-up spec continues the committed one by its id. (findings 65, 121)
- Doctor's fix for pending work on a live claim is the holder's own seal onto its spec, not a new follow up spec; it is runnable for the holder and named for the holder or a human to everyone else. Doctor's own follow up spec, used only for files nobody holds, is `doctor-followup-<date>`, titled "follow up to writ doctor findings". (findings 119, 120)

- An override's recorded sentence now says whose call it was. "accepted <other>'s version" only when the other agent's seals removed the lines or their sealed lines replaced them; when the sealer replaced its own lines with its own content it says "removed N own line(s) on purpose after being told" and names other agents only as having touched the file; when both, it says both with counts ("accepted <other>'s version of <file> for N line(s) and removed M own line(s) on purpose after being told"). `writ finish`, `writ seal`, `writ handoff` and `writ why` use this one wording. Records written before 0.4.2 are described without naming an author. (finding 122)
- `writ spec done` after a finish committed the agent's spec exits 0, names the spec and the commit ("already committed ... nothing to close"), and keeps the summary on the spec as a post-commit note that `writ handoff` shows; it no longer says "no spec claimed". (finding 124)

### Added

- `writ handoff [--since <seal|time|last-finish>] [--format markdown|brief|json] [--survival]`: the agents that worked, one line per spec (title, seals, state, the committed spec it continues), every file more than one spec sealed and how it resolved (`kept`, `superseded`, `accepted_after_told`, `mixed`, `rewrote_own`, with the recorded override sentence), open stale rewrite notices, unsealed work and whose it is, the doctor result, and the one next action. Read only. The next action is doctor's: `writ doctor` gains `next_action` (JSON) and a `next:` line, computed once and shown by both, and it never says converge. Python `Repository.handoff()` / `handoff_text()`, MCP `writ_handoff`.
- A Claude Code SessionEnd hook, installed by `writ init -y` beside the SessionStart hook (same PATH-first writ resolution, silent, never fails the session's exit). It runs the hidden `writ session-end`, which records the host's session end under `.writ/agents/claudecode/ended/` with the claims the session held; `/clear` and `/resume` record nothing. `writ spec release --stale` and doctor's stale_claim check take a matching record as proof the holder is gone when the pid cannot be judged (no process table, another host); a live pid always wins, and doctor only reads records. A project with the start hook but no end hook reports `version_skew` until `writ init -y`.
- `writ why <file> [--format markdown|json]`: every seal of the file in order with its spec and agent, the lines each added and removed, any override in its recorded words, and the merge (finish commit and specs) that produced the current content. Read only. Python `Repository.why()`, MCP `writ_why`.

## [0.4.1] — 2026-10-12

### Fixed

- Committed specs' seal chains no longer count as diverged branches and no longer feed `integration_risk` (contention, scope violations, divergence); `converge-all` no longer offers them. A repository whose work is all committed reads risk low with no converge action. `next` defers to doctor: under a clean doctor, converge and review_risk are never shown at high priority (a blocking dependency still is). (finding 97)
- `writ spec release <id> --stale` releases another agent's claim only with proof its holder is gone: same host and the recorded pid has exited, or now belongs to a process with a different start time. A live holder, another host, or a claim without a recorded pid, start time and host is refused with the missing evidence named; `--stale` never acts as `--force`. Doctor's `stale_claim` fix is `--stale`; a claim writ cannot judge has no fix command and names the human's `--force`. No doctor fix command contains `--force`. A human `--force` release is recorded on the spec (`release_forced: true`) and as a `claim_force_released` event. Python `spec_release(..., stale=True)` and the MCP `writ_spec_release` `stale` parameter match. (finding 91)
- `writ seal` with no spec: an explicit `--agent` is refused exactly like an agent detected from the environment (finding 98); under `[security] claim_enforcement = "strict"` a human's seal is refused too and nothing is recorded (finding 100); the human warning and every refusal name the full fix, `writ spec add "brief description of your task" --claim` (finding 99).
- A seal refused for removing its spec's own sealed lines now says whether another agent worked on the file since your last seal of it (naming them) or nobody did, shows the seals that added the lines, and offers both choices: put them back, or accept the other version / remove them on purpose with the exact `--allow-removals` command. A seal that uses `--allow-removals` records `override_context` (path, other agents, lines, adding seals) and `writ seal` prints it. Another spec's removal excuses your line only if that spec's version saw the seal that added it (finding 105, seal-time half). `writ finish --accept-removals <seal>` accepts a seal's captured removals for the survival tier. (findings 102, 105)
- The seal-time own-line check also protects lines on files whose base came from a plain git commit (files that predate `writ init` or arrived outside writ): a spec's first seal of such a file is measured against the spec's genesis snapshot or the git commit it started from, not an empty file. Before, the check passed silently on those files. (finding 106)
- `writ doctor --survival` (on demand and on the watch interval) computes the merge `writ finish` would make in memory: it stores no object and writes neither `stale_rewrite_notices.json` nor `convergence_v3_pending.json`. Finish still records them when it runs. (finding 110)
- The survival audit no longer reports long-closed specs' work as lost. It reads removals from every spec's seal chain (it read only the main chain, so most later edits looked like losses), checks only distinctive lines (not blank, not text the file already had), counts a later seal of a since-committed spec as superseding a line, skips specs not yet committed when checking against git HEAD, and reports a sealed file that git ignores as such. Each superseded line names the seal, the spec and the reason. On writ's own store: 263 lost against HEAD before, 0 after. (finding 77)
- `writ doctor --survival` runs the survival tier: every line a spec sealed must still be there, or a later seal must have replaced it. Specs not yet committed are checked against the working tree, committed ones against HEAD; the check covers open specs and those sealed or committed since the last green result, and is cached until a seal, a spec record or an audited file changes. A lost line is a red `survival` finding naming the line, the path and the seal that added it; a sealed file git ignores is a yellow one naming the ignore rule. writ refuses once and explains; if you confirm the removal after that (`--allow-removals`), writ records your confirmation and does not second guess it. The one exception it reports, as a yellow note that never blocks: the confirmed seal recorded another spec's sealed version of the file in place of your lines; `writ finish --accept-removals <seal>` confirms that too. If the other agent never sealed its version, writ has no record of it, and your confirmed deletion stands. `writ finish` runs it on the tree it will commit and refuses before staging anything, listing each lost line and its seal (`finish_refused`, reason `survival_check`), unless `--force`. `writ watch` reruns it when the store changes. The headline reads `fast checks clean; survival green as of <seal>`, and says `safe to finish` only when both tiers are green on the current state; `survival_last_green` is populated.

## [0.4.0] — 2026-10-06

### Added

- `writ doctor` runs the fast tier: six checks with stable ids (`store_integrity`, `stale_claim`, `committed_spec_seal`, `unsealed_at_risk`, `version_skew`, `left_out`). Each finding names what is wrong, the paths involved, and the exact command that clears it when pasted. `--format json` for scripts; exit 0 when clean, 1 on any finding. The first line always names the tier that ran and the survival state; on a clean repository it reads `fast checks clean; survival check not available until 0.4.1`.
- `writ finish` runs doctor first and refuses on a red finding unless `--force`. `writ watch` runs doctor every interval and reports when the findings change. `writ context --format brief` carries one `doctor:` line.
- Every finish refusal (doctor, build check, survival check, unresolved convergence, `--strict`) is recorded as a `finish_refused` event in `.writ/security/events.jsonl` with the reason, specs and files.
- `writ repair` also repairs the `.writ` layout: missing directories, `version.toml`, the main HEAD and index (rebuilt from the newest seal), an unparseable `config.toml` (moved aside), and unparseable seal or spec records (moved to `.writ/quarantine/`, never deleted). For objects no source can regenerate it prints `writ doctor --allow-missing <prefix>...`, which records the loss as accepted under `[doctor] allow_missing`.
- `[doctor]` settings in `.writ/config.toml`: `stale_claim_minutes` (default 120), `unsealed_minutes` (default 30), `allow_missing`.
- Claims record the claiming session's process and host, so doctor can tell a claim whose holder has exited.
- Python: `Repository.doctor()` returns the fast-tier report (it returned the 0.3 layout checks).

### Fixed

- `writ finish` no longer lists files identical to git HEAD as left out.

## [0.3.0] — 2026-10-05

Two agents can now share one directory: each seal takes only its own spec's files, closing a spec never sweeps another agent's work, and `writ finish` commits only what was sealed.

### Fixed

- Re-running `writ init` on an existing project is a refresh: it rewrites writ's own CLAUDE.md block, skills, SessionStart hook and settings instruction from the current template (keeping your other hooks, instructions, permissions and keys) and never seals. A moved git HEAD is reported with `writ bridge import` instead of being re-imported. An unparseable `.claude/settings.json` is reported and left unchanged instead of being replaced.
- The generated skills teach the same `writ seal -s "..." --paths <files>` and `writ spec add "..." --scope "..."` forms as the CLAUDE.md block.
- `--scope "app.py,models.py,tests/*"` is three entries, as agents write it; it was stored as one literal pattern that matched nothing (the repeated flag still works, and specs stored the old way match per item).
- The SessionStart hook, the CLAUDE.md and AGENTS.md blocks, `.writ/AGENT_INSTRUCTIONS.md`, the settings instruction and the generated skills now render the workflow from one source, so the hook no longer contradicts the block on claims or `--scope`.
- `writ spec done` without `-s` uses the spec title as the summary, so finish output and commit messages never show "(no summary)"; the templates show `writ spec done -s "<what you did>"`.
- **Closing a spec could lose that spec's own edits to a shared file, and record another agent's edit as its own.** `writ spec done` sealed every file on disk, so if another spec's version of a shared file was there at that moment, the closing seal recorded it and the spec's earlier edit vanished from its history; convergence and `writ finish` then committed the file without it and reported no conflict. The loss happened when the spec closed, not during the merge. It affected workspaces, where specs start from a common base, and shared directories when an agent rewrote a file from a stale copy; specs in one directory whose later seals already held the earlier edits were not affected. We found it by rebuilding each spec's sealed content and checking that every added line survived into the commit; writ now runs that check itself (see Survival checks under Added). `writ spec done` now seals only the spec's own files.
- In a shared directory, convergence could add back lines that a later spec had deliberately removed, including code another spec moved. Convergence now recognizes when one version was written on top of another and merges only genuinely concurrent versions.
- The escalate strategy no longer settles a conflict by keeping the longer version; escalated files report no merged hash.
- `writ finish --auto` and `writ finish --accept` honor `--strategy`; they previously ignored it and committed as `single`.
- Diff alignment above 10,000 lines is correct again.
- Convergence no longer writes unreferenced record objects into the store, and pending merge results are protected from garbage collection until they are written out.
- `writ init --bare` now adds `.writ/` to `.gitignore`, so the store is never committed by `git add`.

### Changed

- Five behavior changes for single agent users:
  - (a) A stale claim held by another agent id forces `--paths` on `writ seal`. Release it with `writ spec release <id>` (`--force` when you are not the holder).
  - (b) `writ spec done` without pending files of its own makes no seal; it closes the spec and says so.
  - (c) `writ finish` no longer commits unsealed edits by default. It stages the sealed content of completed specs and lists what it leaves out; `--include-unsealed` restores the old behavior.
  - (d) `writ seal` no longer silently indexes untouched pending files; files it does not capture stay pending for their owner.
  - (e) Python and MCP `seal()` default to status `in-progress`; a seal no longer completes its spec unless asked.
- `writ seal` and `writ spec done` refuse a spec that is already committed to git (also in the Python and MCP bindings). Finish never staged such a seal and the spec could not be reopened, so the file stayed one version behind; the error names the commit and gives the `writ spec add "..." --claim` command for a new spec. Archiving a committed spec is unchanged.
- Nested `.gitignore` files and the global git excludes file (`core.excludesFile`) are honored like git.
- `writ init` never rewrites a committed `.mcp.json` and `writ uninit` never deletes one. For an untracked `.mcp.json`, init adds writ's server and uninit removes only that entry; other servers are kept. The writ repository ships `.mcp.json`, so Claude Code picks up writ's MCP tools on clone.
- The repository schema is now version 3. Writ 0.3.0 upgrades a repo on first open, after which writ 0.2.x refuses it with "please update writ": 0.2.x cannot read spec records written by 0.3.0. Upgrade every machine and CI job that touches the repo together. From 0.3.0 on, an older writ opening a newer repository stops before reading any record with "this repository uses writ schema vN; upgrade to X or newer", and spec, index and bridge records ignore fields they do not know instead of failing (seal records stay strict).
- `writ finish` runs `cargo check` on the staged tree before every commit in a Cargo project and refuses to commit a tree that does not compile; `--no-check` or `[workflow] finish_check = false` turns it off.
- `--strategy per-spec` needs specs that compile independently; when every spec touches the same core files, nothing is committed and the default `single` strategy is the right choice.
- `writ spec add` no longer claims the spec unless `--claim` is passed.
- `writ finish` never cancels or archives specs; `--archive-unclaimed` does.
- Seals respect claims: sealing to a spec another agent holds warns with the holder named, and is refused under `[security] claim_enforcement = "strict"`. The existing `[security] scope_enforcement` key is now read.
- Existing projects get the new generated instructions, hook and skills only when `writ init` is run again in the project. It refreshes the managed CLAUDE.md block, the hook and the skills, and leaves the store and specs untouched.
- Writ protects sealed work, not unsealed work. Until an agent's first seal, another agent can still overwrite its edits on disk. Seal early.

### Added

- Survival checks at seal time: a seal or `writ spec done` that would remove a line the same spec added earlier is refused, naming the file, the lines and the command to proceed; `--allow-removals <path>` lifts it for one file.
- Survival checks at merge time: `writ finish` and `writ converge-all` check that every spec's sealed additions survive the merge or are covered by a reported conflict; a loss is escalated and nothing is staged. When a later version was written from a stale copy, lines it never saw are kept and a stale rewrite notice names them in the finish output, in the agent's next `writ context` under `stale_rewrite_notices`, and in `.writ/stale_rewrite_notices.json`.
- `writ spec release <id> [--force]` releases a claim; also in Python and MCP.
- `writ spec add --scope <glob>` declares a spec's files up front; a seal without `--paths` takes only files its spec owns.
- `writ repair` regenerates referenced but missing objects from the working tree or git history, verifying every hash before writing; `--dry-run` reports what a run would recover. Available from Python as `Repository.repair(dry_run)`.
- Faster and smaller: the working tree is scanned once per `writ context` call with a size, mtime and inode cache (275 ms to 91 ms on the writ repository), and a linear space diff replaces the quadratic table for diff and three way merge (a 34,000 line file converges in 0.06 s and 34 MB instead of about 10 s and 9 GB; the raspberry_pi profile no longer runs out of memory on large files).
- Status truth: the `writ status` agent column shows the claim holder, every per spec count comes from that spec's own seals, and `writ spec show --format json` emits JSON.
- One agent identity resolver for the CLI, MCP and Python: `--agent`, then `WRIT_AGENT_ID`, then `default_agent`, then the framework session, then `human`. Each Claude Code session gets its own stable id.

---

## [0.2.1] — 2026-10-05

**On 0.2.0, do not run `writ gc run` or `writ finish` until you upgrade.**

### Fixed

- The garbage collector, including the automatic run inside `writ finish`, treated every object carried forward unchanged as garbage. `writ gc run` could delete file contents writ still needs (every file from a git baseline import), and the automatic run inside `writ finish` could remove committed seals and their file contents seven days after a spec was committed. `writ verify` now reports referenced but missing objects, and `gc run` refuses to proceed when any are missing (`--force` overrides).

---

## [0.2.0] — 2026-10-04

### Added

**Convergence v2 (Six Phase Pipeline)**
- Structural diff engine: decomposes files into semantic units (imports, definitions, statements)
- Language aware analyzers for Python, Rust, Go, TypeScript, and JavaScript with generic fallback
- Classification phase: `BothModified`, `DeleteVsModify`, `BothAdded`, `OneAdded`, `Identical`
- Five deterministic resolution patterns: ImportAccumulation (0.95), NonOverlappingDefinitions (0.92), EofAppend (0.92), AdditiveComposition (0.88), SupersetContainment (0.82)
- Dynamic confidence scoring: larger merges receive proportionally more cautious scores
- Phase 4 (spec aware resolution) and Phase 5 (LLM assisted resolution) implemented and feature flagged off
- HardenedVerifier (Phase 6): duplicate definition detection, balanced delimiter checking, content loss detection, conflict marker scanning
- Content traceability: every line in merged output must trace back to an input; novel content is rejected
- Optimized N-agent merge ordering: greedy overlap minimizing algorithm merges disjoint specs first
- Trust adjusted confidence: agent trust levels affect merge confidence scoring
- PropTest integration: three invariant tests running 512 cases each

**Security (Sprints A, B, C)**
- Cryptographic seal integrity: BLAKE3 content hashes, parent seal hashes, chain hashes on every seal
- Ed25519 digital signatures for seal authentication
- `writ verify --chain` validates full seal chain from genesis to HEAD
- `writ verify --seal <id>` verifies individual seal content hash, chain linkage, and signature
- Convergence keypair generated on `writ init`, stored in `.writ/keys/` with AES-GCM encryption and 0600 file permissions
- Agent identity system: `RegisteredAgent` with trust levels (full, standard, restricted, untrusted)
- Agent management: register, suspend, revoke agents via CLI (`writ agent register`)
- Scope enforcement: configurable per agent file scope constraints with warning and enforce modes
- Security event monitoring: append only audit log with severity classification (info, warning, critical)
- Event filtering by severity and event type via `writ security events`
- Events tracked: scope violations, chain hash failures, authentication failures, agent revocations, convergence low confidence, unrecognized agents

**Garbage Collection and Lifecycle Management**
- Spec lifecycle state machine: active, stale, completed, cancelled, archived
- `writ spec complete <id>` and `writ spec cancel <id>` lifecycle transitions
- Stale spec detection: `writ context` warns when specs have no recent activity
- GC plan generation with three layer safety rules (seals never deleted)
- GC execution with tombstones and audit records for every cleanup action
- Four deployment profiles: raspberry-pi (500MB), development (5GB), production (100GB), enterprise (unlimited)
- `writ gc status`, `writ gc run`, `writ gc run --dry-run`, `writ gc storage`, `writ gc log`
- Storage pressure monitoring: warns via security events when usage approaches configured budgets
- Python bindings: `gc_status()`, `gc_dry_run()`, `gc()`, `cancel_spec()`, `complete_spec()`, `storage_report()`

**Storage and Compression**
- zstd compression on stored objects with magic byte format (0x00=raw, 0x01=zstd, 0x02=dict-future)
- Streaming decompression bomb protection with configurable size limits and security event emission
- Per profile compression levels (RPi=1, dev=3, prod=3, enterprise=6)
- Backward compatible: old repositories work without migration
- Compression statistics tracking via `CompressionStats` struct
- Object pruning with reachability analysis and flagged seal safety interlock
- Opportunistic recompression of legacy uncompressed objects

**Test Framework**
- Layer 1: Extracted shared `test_utils.rs`, 33 dedicated diff3 tests, 3 proptest invariant tests. Total: 1,350+ Rust tests.
- Layer 2: `ScenarioBuilder` fluent API for integration tests. 9 convergence scenarios.
- Layer 3: Python contract tests. 29 convergence, 33 security, 51 GC tests. Total: 400+ Python tests.
- Layer 4: YAML scenario runner with timing support. 41 scenarios: 23 convergence, 7 negative, 7 scale, 2 security, 2 e2e. Scale scenarios up to 100 agents.
- Layer 5: Live agent test run framework. TR22: 3 agents, 20 checks, scripted and live modes.

**Upgrade and Migration**
- Schema versioning: `.writ/version.toml` tracks on-disk format version separately from binary version
- Auto-migration on open: repos created before versioning (schema v0) are silently migrated to v1
- Migration runner: sequential, idempotent, with backup before each migration step
- `writ doctor`: read only health check command with 8 checks (version file, schema, directories, index, config, master key, specs, seals)
- `writ doctor --json` for machine readable output
- Clear error when opening a repo created by a newer version of writ
- v0 to v1 migration: creates version.toml, ensures all expected directories, creates HEAD if missing, migrates legacy settings.json to config.toml

**Packaging**
- `pip install writ-vcs` now bundles the `writ` CLI binary via PEP 427 `.data/scripts/`
- Single package install puts both Python API and CLI on PATH

**Documentation Site**
- mdbook based documentation site (`book/` directory)
- Introduction, installation, quickstart, and first convergence walkthrough
- Concepts: seals vs commits, specs and agents, convergence pipeline, security model
- Full CLI reference with all commands and options
- Python SDK reference
- Troubleshooting guide
- CONTRIBUTING.md with development setup and contribution guidelines

**MCP Server (Rust Native)**
- `writ mcp-serve`: native MCP server built in Rust via `rmcp` crate. Ships as part of the `writ` binary — no Python runtime, no separate install
- 21 MCP tools matching the full CLI: context, seal, spec management, status, diff, log, finish, converge, restore, verify, doctor, workspace management
- CLI passthrough architecture: each MCP tool calls the `writ` CLI via subprocess. Same behavior, same output, same enforcement
- `writ mcp-install`: generates `.mcp.json` for Claude Code project integration. Commit to git for zero setup team adoption
- `writ mcp-install --desktop`: generates config for Claude Desktop
- `.mcp.json` auto-generated during `writ init` when Claude Code is detected
- Schema level enforcement: `writ_seal` requires `spec` parameter (C.13), `writ_context` defaults to TOON and writes context token (C.14)

**Slash Commands (Claude Code)**
- 20 slash commands generated by `writ init` in `.claude/commands/`
- Core workflow: `/writ-context`, `/writ-seal`, `/writ-spec-add`, `/writ-spec-done`
- Status and review: `/writ-status`, `/writ-diff`, `/writ-log`, `/writ-show`
- Spec management: `/writ-spec-status`, `/writ-spec-show`, `/writ-spec-reopen`
- Round trip: `/writ-finish`, `/writ-summary`
- Recovery and convergence: `/writ-restore`, `/writ-converge`
- Diagnostics: `/writ-verify`, `/writ-doctor`
- Each command is a thin wrapper around the CLI with accurate flag documentation
- `writ uninit` removes only `writ-*.md` files from `.claude/commands/`, preserving non-writ commands

**Workspaces**
- `writ workspace create <name>`: isolated parallel environments for agent teams. Each workspace gets its own directory, index, HEAD, and file state while sharing the same object store, seal chain, and specs
- `writ workspace list`: overview of all workspaces with paths, spec counts, and completion status
- `writ workspace status [name]`: detailed workspace view with spec progress and seal counts
- `writ workspace delete <name>`: removes workspace state and parallel directory. Seals, specs, and objects preserved in shared store
- `writ spec assign <id> --workspace <name>`: scope spec visibility to a workspace (visible in that workspace and main)
- `writ spec unassign <id>`: remove workspace assignment, making spec globally visible
- Scoped context: `writ context` inside a workspace returns only workspace relevant specs, seals, files, and agent activity
- Cross workspace convergence: `writ converge-workspaces a b` merges workspace file states through the existing convergence engine
- `.writ-workspace` pointer file in parallel directories links back to main project's `.writ/` directory
- All writ commands work from workspace directories automatically — no special flags needed
- 4 new MCP tools: `writ_workspace_create`, `writ_workspace_list`, `writ_workspace_status`, `writ_workspace_delete`
- 3 new slash commands: `/writ-workspace-create`, `/writ-workspace-list`, `/writ-workspace-status`

**Spec-Scoped Sealing**
- `writ seal --spec X` captures only the files that changed since this agent's last seal for spec X. Multiple agents work in the same directory without cross-contamination.
- Per-agent, per-spec baselines: each (agent, spec) pair maintains its own baseline state
- Genesis index: `writ spec add` snapshots the current file index for use as the first seal baseline
- Auto-claiming: first `writ seal --spec X` auto-claims unclaimed spec X for this agent
- Without `--spec`, seal captures the full working directory (backward compatible)

**Writ Watch (Convergence Daemon)**
- `writ watch`: long-running process that monitors for new seals and auto-converges overlapping changes in real time
- Detects overlapping seals from different specs touching the same file, runs convergence automatically
- Terminal mode (default): real-time output showing seal detection, convergence, and conflicts
- Daemon mode (`--daemon`): background process with PID file and log output
- Configuration via `.writ/config.toml` `[watch]` section: interval, auto_converge, max_retries
- Conflict recording: unresolvable overlaps stored in `.writ/conflicts/` and surfaced via `writ status`

**Writ Plan (Batch Task Definition)**
- `writ plan "task1" "task2"`: batch spec creation from inline arguments
- `writ plan -f tasks.txt`: one task per line from file
- Stdin support: `cat tasks.txt | writ plan`
- Titles auto-slugified to spec IDs (e.g. "Implement OAuth2 auth" becomes `implement-oauth2-auth`)

**Spec Claiming**
- `writ spec claim <id>`: explicitly claim an unclaimed spec for the current agent
- Unclaimed specs visible in `writ context` output for agent discovery
- First-claim-wins: second attempt returns actionable error with claiming agent's ID
- Auto-claim on first `writ seal --spec X` if spec is unclaimed

**Agent Adoption Enforcement**
- C.13: `writ seal` without `--spec` in agent context (env var detected) returns exit 1 with actionable error. Human context warns but allows.
- C.14: `writ context` writes timestamp to `.writ/.context_token`. `writ seal` checks freshness (4h window) and warns agents if stale or missing. Warning only, never blocks.

**CLI Naming**
- `writ uninit` replaces `writ uninstall` for removing writ from a project. `writ uninstall` remains as a hidden deprecated alias that prints a notice and delegates to `uninit`.
- `--keep-writignore` flag preserves `.writignore` during uninit
- `--format json` support for machine readable uninit output

### Changed

- Linear diff fallback for large files (10k+ lines) uses O(n) algorithm instead of O(n^2) LCS
- `repo.rs` refactored: convergence engine extracted into `convergence/` module (~10K LOC)
- Convergence conflict reports use structured JSON instead of `<<<<<<<` markers
- Test directories restructured for Layer 1-5 framework

### Optimized

- Context output reduced by 26% (2,283 to 1,685 tokens). Empty spec fields, default enum values, and redundant seal paths are now omitted. Writ delivers 2.5x more information than equivalent git commands at 25% better token efficiency per capability.
- Adaptive context output: empty sections (integration risk, scope violations, diverged branches) are omitted entirely when they carry no information. Output scales with complexity, not a fixed schema.
- Token benchmarks added to CI (F.14b, F.14c): tiktoken cl100k_base verification of all format efficiency claims. Anthropic API script for ground truth Claude token counts.

---

## [0.1.0] — 2026-02-21

Initial public release. AI native version control for agentic systems.

### Added

**Core**
- Content addressable object store (SHA-256) with atomic writes and hash verification on retrieve
- Seals: structured checkpoints with agent identity, spec linkage, verification metadata, and status lifecycle
- Specs: structured requirements with status, dependencies, file scope, and acceptance criteria
- Index tracking with content level diff engine
- Advisory file locking (`flock(2)`) for safe concurrent multi-agent sealing
- Path traversal protection, input sanitization, and hash validation

**Context**
- `writ context`: structured state for agents with specs, seals, working state, agent activity, file contention, integration risk, diverged branches, scope violations, session status
- Spec scoped context filtering
- Integration risk scoring (low/medium/high, 0 to 100)
- File contention map: files touched by 2+ agents, sorted by risk
- Agent activity tracking with per agent file ownership
- Ghost work detection: warns when a seal has 0 file changes

**Convergence**
- Three way merge engine with LCS based edit operations
- `converge-all`: merge all diverged branches in sequence
- `MostRecent` and `MostComplete` strategies
- Post-convergence quality reports with per file decisions and quality scoring
- Structured JSON conflict reports

**Init and Workflow**
- `writ init`: guided interactive setup with environment scanning, git detection, agent framework integration, and output format selection
- `writ init --yes`: non-interactive mode for CI and scripting
- `writ init --spec`: optional spec creation during init
- Agent framework auto detection and configuration for Claude Code, Codex, and generic agents
- `writ install` retained as deprecated alias (prints notice, calls `writ init`)

**Summary and Round Trip**
- `writ summary --format commit|pr|human|json`
- `writ finish`: one command round trip (summary, git add, git commit)

**Restore**
- `writ restore SEAL_ID`: restore working directory to any seal's state
- Immutable history preserved through all operations

**Git Bridge**
- `writ bridge import`: import git working tree as baseline seal
- `writ bridge export`: export seals as git commits with metadata trailers

**Remote Sync**
- `writ push` / `writ pull` for distributed workflows

**Python SDK** (`pip install writ-vcs`)
- `writ.Repository`: open, init, install, seal, context, summary, converge, restore, log, state, diff
- `writ.sdk.Agent`, `writ.sdk.Phase`, `writ.sdk.Pipeline` for orchestrated workflows

**CLI**
- Full command set: install, seal, context, log, summary, finish, converge, converge-all, spec, state, diff, show, restore, bridge, push, pull
- `--format` support (json, human) on most commands

**CI/CD**
- GitHub Actions: Rust + Python test matrix on Ubuntu and macOS
- Release workflow: multi platform wheel builds, PyPI trusted publishing, CLI binary releases

**Testing**
- 537 tests (306 Rust + 231 Python) covering core, CLI, bindings, convergence, install, and workflows
